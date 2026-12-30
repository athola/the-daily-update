//! Hacker News, through its official API: <https://github.com/HackerNews/API>

use std::time::Duration;

use api::http::{fetch_json, HttpError};
use chrono::DateTime;
use data::models::{clean_text, Story};
use futures::future::{BoxFuture, FutureExt};
use futures::stream::{self, StreamExt};
use reqwest::Client;
use serde::Deserialize;

use crate::options::{read, settings};
use crate::{Connector, ConnectorError, Context, Fetched};

const API: &str = "https://hacker-news.firebaseio.com/v0";
const LISTS: [&str; 6] = ["top", "new", "best", "ask", "show", "job"];
const SITE: &str = "https://news.ycombinator.com";

/// Each story is a request of its own
const CONCURRENT_REQUESTS: usize = 10;

/// A few stories that never arrive must not cost the others
const STORY_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default = "top")]
    list: String,
}

fn top() -> String {
    "top".to_string()
}

struct HackerNews {
    client: Client,
    api: String,
    list: String,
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
    if !LISTS.contains(&list.as_str()) {
        return Err(settings("`list` must be top, new, best, ask, show or job"));
    }
    Ok(Box::new(HackerNews {
        client: context.client.clone(),
        api: API.to_string(),
        list,
        limit: context.limit,
    }))
}

impl HackerNews {
    async fn fetch_stories(&self) -> Result<Fetched, ConnectorError> {
        let list = format!("{}/{}stories.json", self.api, self.list);
        let mut ids: Vec<u64> = fetch_json(self.client.get(list)).await?;
        ids.truncate(self.limit);
        let asked = ids.len();

        // `buffered` keeps the order of the list
        let items: Vec<Result<Option<Item>, HttpError>> = stream::iter(ids)
            .map(|id| {
                let request = self.client.get(format!("{}/item/{id}.json", self.api));
                fetch_json(request.timeout(STORY_TIMEOUT))
            })
            .buffered(CONCURRENT_REQUESTS)
            .collect()
            .await;

        let mut stories = Vec::new();
        let mut errors = Vec::new();
        for item in items {
            match item {
                // A deleted story is null
                Ok(item) => stories.extend(item.and_then(to_story)),
                Err(e) => errors.push(e),
            }
        }
        let missing = errors.len();
        let problem = errors
            .pop()
            .map(|error| format!("{missing} of {asked} stories missing: {error}"));
        match problem {
            // The list from the last fetch is better than a few stories
            Some(problem) if missing * 2 > asked => Err(ConnectorError::Failed(problem)),
            // The API sometimes answers with an empty list
            None if stories.is_empty() => {
                Err(ConnectorError::Content("No stories returned".to_string()))
            }
            problem => Ok(Fetched {
                stories,
                problem,
                notes: Vec::new(),
            }),
        }
    }
}

impl Connector for HackerNews {
    fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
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
    use api::test_server::{serve_by_path, serve_each, test_client};

    fn hacker_news(api: String, limit: usize) -> HackerNews {
        HackerNews {
            client: test_client(),
            api,
            list: top(),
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
        let stories = hacker_news(api, 1).fetch().await.unwrap().stories;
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
    async fn a_deleted_story_is_left_out_and_a_missing_one_is_reported() {
        let story = r#"{"id": 1, "title": "Ask HN: Why?", "time": 1175714200}"#;
        for (status, other, problem) in [
            ("200 OK", "null", None),
            ("200 OK", r#"{"id": 2, "title": "x", "dead": true}"#, None),
            (
                "503 Service Unavailable",
                "",
                Some("1 of 2 stories missing: HTTP 503 Service Unavailable"),
            ),
        ] {
            let (api, _requests) = serve_each(&[
                ("200 OK", "", "[1, 2]"),
                ("200 OK", "", story),
                (status, "", other),
            ]);
            let fetched = hacker_news(api, 30).fetch().await.unwrap();
            assert_eq!(fetched.problem.as_deref(), problem);
            assert_eq!(fetched.stories.len(), 1, "{other}");
            assert_eq!(
                fetched.stories[0].url.as_deref(),
                Some("https://news.ycombinator.com/item?id=1")
            );
        }
    }

    #[tokio::test]
    async fn a_list_with_most_stories_missing_is_an_error() {
        let story = r#"{"id": 1, "title": "Story"}"#;
        let (api, _requests) = serve_each(&[
            ("200 OK", "", "[1, 2, 3]"),
            ("200 OK", "", story),
            ("503 Service Unavailable", "", ""),
            ("503 Service Unavailable", "", ""),
        ]);
        let error = hacker_news(api, 30).fetch().await.unwrap_err();
        assert_eq!(
            error.to_string(),
            "2 of 3 stories missing: HTTP 503 Service Unavailable"
        );
    }

    /// The first story is the last to arrive
    #[tokio::test]
    async fn stories_keep_the_order_of_the_list() {
        let stories = [
            r#"{"id": 1, "title": "One"}"#,
            r#"{"id": 2, "title": "Two"}"#,
        ];
        let api = serve_by_path(&[
            ("/topstories.json", "[1, 2]", Duration::ZERO),
            ("/item/1.json", stories[0], Duration::from_millis(200)),
            ("/item/2.json", stories[1], Duration::ZERO),
        ]);
        let fetched = hacker_news(api, 30).fetch().await.unwrap();
        let headlines: Vec<_> = fetched.stories.iter().map(|s| &s.headline).collect();
        assert_eq!(headlines, ["One", "Two"]);
    }

    #[tokio::test]
    async fn no_stories_is_an_error() {
        let (api, _requests) = serve_each(&[("200 OK", "", "[]")]);
        let error = hacker_news(api, 30).fetch().await.unwrap_err();
        assert_eq!(error.to_string(), "No stories returned");

        let (api, _requests) = serve_each(&[("200 OK", "", "[1]"), ("500 Oops", "", "broken")]);
        let error = hacker_news(api, 30).fetch().await.unwrap_err();
        assert!(error.to_string().contains("HTTP 500"), "{error}");
    }
}
