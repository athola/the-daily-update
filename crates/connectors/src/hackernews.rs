//! Hacker News, through its official API: <https://github.com/HackerNews/API>

use api::http::{fetch_json, http_client, HttpError};
use chrono::DateTime;
use data::models::{clean_text, Story};
use futures::future::{BoxFuture, FutureExt};
use futures::stream::{self, StreamExt};
use reqwest::Client;
use serde::Deserialize;

use crate::options::read;
use crate::{Connector, ConnectorError, Context};

const API: &str = "https://hacker-news.firebaseio.com/v0";
const SITE: &str = "https://news.ycombinator.com";

/// Each story is a request of its own
const CONCURRENT_REQUESTS: usize = 10;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default)]
    list: List,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(try_from = "String")]
enum List {
    #[default]
    Top,
    New,
    Best,
    Ask,
    Show,
    Job,
}

impl TryFrom<String> for List {
    type Error = &'static str;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Ok(match name.as_str() {
            "top" => Self::Top,
            "new" => Self::New,
            "best" => Self::Best,
            "ask" => Self::Ask,
            "show" => Self::Show,
            "job" => Self::Job,
            _ => return Err("`list` must be top, new, best, ask, show or job"),
        })
    }
}

impl List {
    fn path(self) -> &'static str {
        match self {
            Self::Top => "topstories",
            Self::New => "newstories",
            Self::Best => "beststories",
            Self::Ask => "askstories",
            Self::Show => "showstories",
            Self::Job => "jobstories",
        }
    }
}

struct HackerNews {
    client: Client,
    api: String,
    list: List,
    limit: usize,
}

#[derive(Deserialize)]
struct Item {
    id: u64,
    title: Option<String>,
    url: Option<String>,
    score: Option<u32>,
    descendants: Option<u32>,
    time: Option<i64>,
    #[serde(default)]
    dead: bool,
    #[serde(default)]
    deleted: bool,
}

pub(crate) fn build(
    options: toml::Table,
    context: &Context,
) -> Result<Box<dyn Connector>, ConnectorError> {
    let Options { list } = read(options)?;
    Ok(Box::new(HackerNews {
        client: http_client()?,
        api: API.to_string(),
        list,
        limit: context.limit,
    }))
}

impl HackerNews {
    async fn fetch_stories(&self) -> Result<Vec<Story>, ConnectorError> {
        let list = format!("{}/{}.json", self.api, self.list.path());
        let ids: Vec<u64> = fetch_json(self.client.get(list)).await?;

        // `buffered` keeps the order of the list
        let items: Vec<Result<Option<Item>, HttpError>> = stream::iter(ids)
            .take(self.limit)
            .map(|id| fetch_json(self.client.get(format!("{}/item/{id}.json", self.api))))
            .buffered(CONCURRENT_REQUESTS)
            .collect()
            .await;

        let mut stories = Vec::new();
        let mut error = None;
        for item in items {
            match item {
                Ok(item) => stories.extend(item.and_then(to_story)),
                Err(e) => error = Some(e),
            }
        }
        match (stories.is_empty(), error) {
            (true, Some(error)) => Err(error.into()),
            // The API sometimes answers with an empty list
            (true, None) => Err(ConnectorError::Content("No stories returned".to_string())),
            (false, Some(error)) => {
                log::warn!("Some Hacker News stories were left out: {error}");
                Ok(stories)
            }
            (false, None) => Ok(stories),
        }
    }
}

impl Connector for HackerNews {
    fn fetch(&self) -> BoxFuture<'_, Result<Vec<Story>, ConnectorError>> {
        self.fetch_stories().boxed()
    }
}

fn to_story(item: Item) -> Option<Story> {
    if item.dead || item.deleted {
        return None;
    }
    let headline = clean_text(&item.title?);
    if headline.is_empty() {
        return None;
    }
    let discussion = format!("{SITE}/item?id={}", item.id);
    Some(Story {
        id: item.id.to_string(),
        headline,
        source: Some("Hacker News".to_string()),
        url: Some(item.url.unwrap_or(discussion)),
        score: item.score,
        comments: item.descendants,
        published_at: item.time.and_then(|time| DateTime::from_timestamp(time, 0)),
        ..Story::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::test_server::{serve_each, test_client};

    fn hacker_news(api: String, limit: usize) -> HackerNews {
        HackerNews {
            client: test_client(),
            api,
            list: List::Top,
            limit,
        }
    }

    #[tokio::test]
    async fn stories_come_from_the_list_up_to_the_limit() {
        // One story, so that the order of the requests is certain
        let (api, requests) = serve_each(&[
            ("200 OK", "", "[8863, 1, 2]"),
            (
                "200 OK",
                "",
                r#"{"by": "dhouston", "descendants": 71, "id": 8863, "score": 104,
                    "time": 1175714200, "title": "My YC app: Dropbox\u001b[2J",
                    "type": "story", "url": "http://www.getdropbox.com/u/2/screencast.html"}"#,
            ),
        ]);
        let stories = hacker_news(api, 1).fetch().await.unwrap();
        assert_eq!(
            stories,
            [Story {
                id: "8863".to_string(),
                headline: "My YC app: Dropbox [2J".to_string(),
                source: Some("Hacker News".to_string()),
                url: Some("http://www.getdropbox.com/u/2/screencast.html".to_string()),
                score: Some(104),
                comments: Some(71),
                published_at: DateTime::from_timestamp(1175714200, 0),
                ..Story::default()
            }]
        );
        assert!(requests
            .recv()
            .unwrap()
            .starts_with("GET /topstories.json "));
        assert!(requests.recv().unwrap().starts_with("GET /item/8863.json "));
    }

    #[tokio::test]
    async fn a_missing_story_is_left_out() {
        let story = r#"{"id": 1, "title": "Ask HN: Why?", "time": 1175714200}"#;
        for other in ["null", r#"{"id": 2, "title": "x", "dead": true}"#, "oops"] {
            let (api, _requests) = serve_each(&[
                ("200 OK", "", "[1, 2]"),
                ("200 OK", "", story),
                ("200 OK", "", other),
            ]);
            let stories = hacker_news(api, 30).fetch().await.unwrap();
            assert_eq!(stories.len(), 1, "{other}");
            assert_eq!(
                stories[0].url.as_deref(),
                Some("https://news.ycombinator.com/item?id=1")
            );
        }
    }

    #[tokio::test]
    async fn no_stories_is_an_error() {
        let (api, _requests) = serve_each(&[("200 OK", "", "[]")]);
        let error = hacker_news(api, 30).fetch().await.unwrap_err();
        assert_eq!(error.to_string(), "No stories returned");

        let (api, _requests) = serve_each(&[("200 OK", "", "[1]"), ("500 Oops", "", "broken")]);
        let error = hacker_news(api, 30).fetch().await.unwrap_err();
        assert!(error.to_string().starts_with("HTTP 500"), "{error}");
    }
}
