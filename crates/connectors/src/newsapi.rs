//! Top headlines from NewsAPI

use api::http::{fetch_json, HttpError};
use api::location::extract_location_from_news;
use chrono::{DateTime, Utc};
use config::ApiKey;
use data::models::{clean_text, Story};
use futures::future::{BoxFuture, FutureExt};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;

use crate::options::{read, settings};
use crate::{Connector, ConnectorError, Context, Fetched};

const NEWS_API_BASE_URL: &str = "https://newsapi.org/v2";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default = "us")]
    country: String,
}

fn us() -> String {
    "us".to_string()
}

struct NewsApi {
    client: Client,
    key: ApiKey,
    country: String,
    limit: usize,
}

/// Response from NewsAPI /v2/top-headlines endpoint
#[derive(Debug, Deserialize)]
struct NewsApiResponse {
    status: String,
    articles: Option<Vec<NewsApiArticle>>,
    message: Option<String>,
}

/// Article from NewsAPI response
#[derive(Debug, Deserialize)]
struct NewsApiArticle {
    source: Option<NewsApiSource>,
    title: Option<String>,
    description: Option<String>,
    url: Option<String>,
    #[serde(rename = "publishedAt")]
    published_at: Option<String>,
}

/// Source information from NewsAPI
#[derive(Debug, Deserialize)]
struct NewsApiSource {
    name: Option<String>,
}

pub(crate) fn build(
    options: toml::Table,
    context: &Context,
) -> Result<Box<dyn Connector>, ConnectorError> {
    let Options { country } = read(options)?;
    let key = context.keys.news.clone();
    Ok(Box::new(NewsApi {
        client: context.client.clone(),
        key: key.ok_or_else(|| settings("NEWS_API_KEY is missing or invalid"))?,
        country,
        limit: context.limit,
    }))
}

impl NewsApi {
    /// Build the headlines request. The endpoint has no date parameters.
    fn headlines_request(&self) -> RequestBuilder {
        self.client
            .get(format!("{NEWS_API_BASE_URL}/top-headlines"))
            .header("X-Api-Key", self.key.as_str())
            .query(&[
                ("country", &self.country),
                ("pageSize", &self.limit.to_string()),
            ])
    }
}

impl Connector for NewsApi {
    fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
        async {
            let response = fetch_json(self.headlines_request()).await;
            parse_headlines(response.map_err(explain)?, self.limit)
        }
        .boxed()
    }
}

fn explain(error: HttpError) -> ConnectorError {
    if error.is_unauthorized() {
        ConnectorError::Failed(format!("Check NEWS_API_KEY. {error}"))
    } else {
        error.into()
    }
}

fn parse_headlines(response: NewsApiResponse, limit: usize) -> Result<Fetched, ConnectorError> {
    if response.status != "ok" {
        let message = response.message.as_deref().unwrap_or("Unknown API error");
        let message = clean_text(message);
        return Err(ConnectorError::Failed(format!("API error: {message}")));
    }

    let articles = response.articles.unwrap_or_default();
    let received = articles.len();
    let mut stories: Vec<Story> = articles.into_iter().filter_map(to_story).collect();
    if stories.is_empty() {
        return Err(ConnectorError::Content(match received {
            0 => "No headlines returned".to_string(),
            _ => format!("None of the {received} headlines received had a title and a date"),
        }));
    }
    let notes = match received - stories.len() {
        0 => Vec::new(),
        skipped => vec![format!(
            "Skipped {skipped} of {received} headlines without a usable title or date"
        )],
    };
    stories.truncate(limit);
    Ok(Fetched {
        stories,
        notes,
        ..Fetched::default()
    })
}

/// Convert an article, or skip it if it has no usable title or date
fn to_story(article: NewsApiArticle) -> Option<Story> {
    let source = article.source.and_then(|s| s.name).map(|s| clean_text(&s));
    let headline = clean_text(&article.title?);
    let headline = without_publisher(&headline, source.as_deref()).to_string();
    if headline.is_empty() {
        return None;
    }
    let published_at = DateTime::parse_from_rfc3339(&article.published_at?)
        .ok()?
        .with_timezone(&Utc);
    let location = extract_location_from_news(&headline, article.description.as_deref());

    Some(Story {
        headline,
        source,
        url: article.url,
        location,
        published_at: Some(published_at),
        ..Story::default()
    })
}

/// Remove a trailing " - Publisher". The source is shown separately, and a name such as
/// "Los Angeles Times" would be taken for the story's city.
fn without_publisher<'a>(headline: &'a str, source: Option<&str>) -> &'a str {
    match (headline.rsplit_once(" - "), source) {
        (Some((story, publisher)), Some(source))
            if !story.is_empty() && publisher.eq_ignore_ascii_case(source) =>
        {
            story
        }
        _ => headline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::test_server::test_client;
    use reqwest::StatusCode;

    fn parse(json: &str, limit: usize) -> Result<Vec<Story>, ConnectorError> {
        parse_headlines(serde_json::from_str(json).unwrap(), limit).map(|fetched| fetched.stories)
    }

    #[test]
    fn request_uses_documented_parameters_and_hides_the_key() {
        let news_api = NewsApi {
            client: test_client(),
            key: ApiKey::parse("SECRET").unwrap(),
            country: us(),
            limit: 10,
        };
        let request = news_api.headlines_request().build().unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://newsapi.org/v2/top-headlines?country=us&pageSize=10"
        );
        assert_eq!(request.headers()["X-Api-Key"], "SECRET");
    }

    #[test]
    fn articles_are_converted_and_cleaned() {
        let news = parse(
            r#"{"status": "ok", "articles": [{
                "source": {"name": "CNN"},
                "title": "Storm\u001b[2J nears Miami",
                "description": null,
                "url": "https://example.com/1",
                "publishedAt": "2026-01-02T03:04:05Z"
            }]}"#,
            10,
        )
        .unwrap();

        assert_eq!(news[0].headline, "Storm [2J nears Miami");
        assert_eq!(news[0].source.as_deref(), Some("CNN"));
        assert_eq!(news[0].location.as_deref(), Some("Miami, FL"));
        assert_eq!(
            news[0].published_at.unwrap().to_rfc3339(),
            "2026-01-02T03:04:05+00:00"
        );
    }

    #[test]
    fn unusable_articles_are_skipped_and_the_limit_applies() {
        let news = parse(
            r#"{"status": "ok", "articles": [
                {"title": null, "publishedAt": "2026-01-02T03:04:05Z"},
                {"title": " \u001b ", "publishedAt": "2026-01-02T03:04:05Z"},
                {"title": "No date"},
                {"title": "Bad date", "publishedAt": "yesterday"},
                {"title": "Good", "source": {"name": null}, "publishedAt": "2026-01-02T03:04:05Z"},
                {"title": "Extra", "publishedAt": "2026-01-02T03:04:05Z"}
            ]}"#,
            1,
        )
        .unwrap();
        let headlines: Vec<_> = news.iter().map(|n| n.headline.as_str()).collect();
        assert_eq!(headlines, ["Good"]);
    }

    #[test]
    fn api_errors_are_reported() {
        let error = parse(r#"{"status": "error", "message": "rate limited"}"#, 10).unwrap_err();
        assert_eq!(error.to_string(), "API error: rate limited");
    }

    #[test]
    fn the_publisher_is_not_part_of_the_story() {
        let news = parse(
            r#"{"status": "ok", "articles": [{
                "source": {"name": "Los Angeles Times"},
                "title": "Wildfire forces thousands out - Los Angeles Times",
                "description": "Crews in Seattle are fighting the blaze",
                "publishedAt": "2026-01-02T03:04:05Z"
            }]}"#,
            10,
        )
        .unwrap();
        assert_eq!(news[0].headline, "Wildfire forces thousands out");
        assert_eq!(news[0].location.as_deref(), Some("Seattle, WA"));

        for (headline, source) in [
            ("Storm nears - what to know", Some("CNN")),
            (" - CNN", Some("CNN")),
            ("Storm nears - CNN", None),
        ] {
            assert_eq!(without_publisher(headline, source), headline);
        }
    }

    #[test]
    fn unusable_headlines_differ_from_none() {
        for (articles, expected) in [
            ("[]", "No headlines returned"),
            (
                r#"[{"title": "No date"}]"#,
                "None of the 1 headlines received had a title and a date",
            ),
        ] {
            let json = format!(r#"{{"status": "ok", "articles": {articles}}}"#);
            assert_eq!(parse(&json, 10).unwrap_err().to_string(), expected);
        }
    }

    #[test]
    fn a_refused_key_is_named() {
        let refused = |status| {
            let message = "no".to_string();
            explain(HttpError::Status { status, message }).to_string()
        };
        assert_eq!(
            refused(StatusCode::UNAUTHORIZED),
            "Check NEWS_API_KEY. HTTP 401 Unauthorized: no"
        );
        assert_eq!(refused(StatusCode::BAD_GATEWAY), "HTTP 502 Bad Gateway: no");
    }
}
