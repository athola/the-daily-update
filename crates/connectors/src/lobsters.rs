//! Lobsters, through the JSON form of its pages

use api::http::fetch_json;
use chrono::DateTime;
use data::models::{clean_text, Story};
use futures::future::{BoxFuture, FutureExt};
use reqwest::{Client, Url};
use serde::Deserialize;

use crate::options::{read, settings};
use crate::{Connector, ConnectorError, Context, Fetched};

const SITE: &str = "https://lobste.rs";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    /// "hottest" if neither this nor `tags` is set
    list: Option<String>,
    /// Take the stories with any of these tags instead of a list
    #[serde(default)]
    tags: Vec<String>,
}

struct Lobsters {
    client: Client,
    page: Url,
    limit: usize,
}

#[derive(Deserialize)]
struct Post {
    short_id: String,
    title: String,
    /// Empty or null for a text post
    url: Option<String>,
    comments_url: String,
    created_at: String,
    /// Can be negative
    score: i64,
    comment_count: u32,
    #[serde(default)]
    tags: Vec<String>,
}

pub(crate) fn build(
    options: toml::Table,
    context: &Context,
) -> Result<Box<dyn Connector>, ConnectorError> {
    Ok(Box::new(Lobsters {
        client: context.client.clone(),
        page: page(SITE, &read(options)?)?,
        limit: context.limit,
    }))
}

fn page(site: &str, options: &Options) -> Result<Url, ConnectorError> {
    let valid = |tag: &String| {
        !tag.is_empty()
            && tag
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_+.".contains(c))
    };
    let path = match (options.list.as_deref(), options.tags.as_slice()) {
        (list, []) => match list.unwrap_or("hottest") {
            list @ ("hottest" | "newest") => list.to_string(),
            _ => return Err(settings("`list` must be hottest or newest")),
        },
        (None, tags) if tags.iter().all(valid) => format!("t/{}", tags.join(",")),
        (None, _) => return Err(settings("`tags` must be names such as \"rust\"")),
        (Some(_), _) => return Err(settings("set either `list` or `tags`")),
    };
    Url::parse(&format!("{site}/{path}.json")).map_err(|e| settings(e.to_string()))
}

impl Connector for Lobsters {
    fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
        async {
            let posts: Vec<Post> = fetch_json(self.client.get(self.page.clone())).await?;
            if posts.is_empty() {
                return Err(ConnectorError::Content("No stories returned".to_string()));
            }
            let stories = posts.into_iter().filter_map(to_story);
            Ok(stories.take(self.limit).collect::<Vec<_>>().into())
        }
        .boxed()
    }
}

fn to_story(post: Post) -> Option<Story> {
    let headline = clean_text(&post.title);
    if headline.is_empty() {
        return None;
    }
    Some(Story {
        id: post.short_id,
        headline,
        source: Some("Lobsters".to_string()),
        url: post
            .url
            .filter(|url| !url.is_empty())
            .or(Some(post.comments_url)),
        tags: post.tags,
        score: Some(u32::try_from(post.score.max(0)).unwrap_or(u32::MAX)),
        comments: Some(post.comment_count),
        published_at: DateTime::parse_from_rfc3339(&post.created_at)
            .ok()
            .map(|date| date.to_utc()),
        ..Story::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::test_server::{serve, test_client};

    #[tokio::test]
    async fn posts_become_stories() {
        let site = serve(
            "200 OK",
            "",
            r#"[{"short_id": "pcfvnq", "created_at": "2026-12-27T21:42:03.404-06:00",
                 "title": "Portable binaries", "url": "https://example.com/a", "score": 27,
                 "flags": 0, "comment_count": 4, "submitter_user": "someone",
                 "tags": ["rust", "linux"], "comments_url": "https://lobste.rs/s/pcfvnq/a"},
                {"short_id": "blank", "created_at": "", "title": " ", "url": "", "score": 1,
                 "comment_count": 0, "comments_url": "https://lobste.rs/s/blank"},
                {"short_id": "b", "created_at": "2026-12-27T21:42:03.404-06:00",
                 "title": "What are you doing?", "url": null, "score": -2, "comment_count": 0,
                 "tags": ["ask"], "comments_url": "https://lobste.rs/s/b/what"},
                {"short_id": "c", "created_at": "", "title": "Over the limit", "url": "", "score": 1,
                 "comment_count": 0, "comments_url": "https://lobste.rs/s/c"}]"#,
        );
        let options = read(toml::Table::new()).unwrap();
        let connector = Lobsters {
            client: test_client(),
            page: page(&site, &options).unwrap(),
            limit: 2,
        };
        let stories = connector.fetch().await.unwrap().stories;
        assert_eq!(stories.len(), 2);
        assert_eq!(stories[0].id, "pcfvnq");
        assert_eq!(stories[0].tags, ["rust", "linux"]);
        assert_eq!((stories[0].score, stories[0].comments), (Some(27), Some(4)));
        assert_eq!(
            stories[0].published_at.unwrap().to_rfc3339(),
            "2026-12-28T03:42:03.404+00:00"
        );
        assert_eq!(
            stories[1].url.as_deref(),
            Some("https://lobste.rs/s/b/what")
        );
        assert_eq!(stories[1].score, Some(0));
    }

    #[test]
    fn the_page_follows_the_options() {
        for (options, expected) in [
            ("", Some("https://lobste.rs/hottest.json")),
            ("list = 'newest'", Some("https://lobste.rs/newest.json")),
            (
                "tags = ['rust', 'c++']",
                Some("https://lobste.rs/t/rust,c++.json"),
            ),
            ("list = 'top'", None),
            ("tags = ['../login']", None),
            ("list = 'newest'\ntags = ['rust']", None),
        ] {
            let options = read(options.parse().unwrap()).unwrap();
            let page = page(SITE, &options).ok();
            assert_eq!(page.as_ref().map(Url::as_str), expected);
        }
    }
}
