//! NewsAPI client for fetching top headlines

use chrono::{DateTime, Utc};
use config::ApiKey;
use data::models::{clean_text, NewsItem};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use thiserror::Error;

use crate::http::{fetch_json, http_client, HttpError};
use crate::location::extract_location_from_news;

const NEWS_API_BASE_URL: &str = "https://newsapi.org/v2";

#[derive(Debug, Error)]
pub enum NewsApiError {
    #[error(transparent)]
    Http(#[from] HttpError),

    #[error("API error: {0}")]
    ApiError(String),

    #[error("None of the {0} headlines received had a title and a date")]
    NoUsableHeadlines(usize),
}

impl NewsApiError {
    /// Whether the provider refused the API key
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Http(error) if error.is_unauthorized())
    }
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

/// Client for interacting with NewsAPI
pub struct NewsClient {
    api_key: ApiKey,
    client: Client,
}

impl NewsClient {
    /// Create a new NewsAPI client with the provided API key
    pub fn new(api_key: ApiKey) -> Result<Self, HttpError> {
        Ok(Self {
            api_key,
            client: http_client()?,
        })
    }

    /// Build the headlines request. The endpoint has no date parameters.
    fn headlines_request(&self, country: &str, limit: usize) -> RequestBuilder {
        self.client
            .get(format!("{}/top-headlines", NEWS_API_BASE_URL))
            .header("X-Api-Key", self.api_key.as_str())
            .query(&[("country", country), ("pageSize", &limit.to_string())])
    }
}

impl crate::NewsProvider for NewsClient {
    async fn fetch_top_headlines(
        &self,
        country: &str,
        limit: usize,
    ) -> Result<Vec<NewsItem>, NewsApiError> {
        let response = fetch_json(self.headlines_request(country, limit)).await?;
        parse_headlines(response, limit)
    }
}

fn parse_headlines(response: NewsApiResponse, limit: usize) -> Result<Vec<NewsItem>, NewsApiError> {
    if response.status != "ok" {
        let message = response.message.as_deref().unwrap_or("Unknown API error");
        return Err(NewsApiError::ApiError(clean_text(message)));
    }

    let fetched_at = Utc::now();
    let articles = response.articles.unwrap_or_default();
    let received = articles.len();
    let news: Vec<NewsItem> = articles
        .into_iter()
        .filter_map(|article| to_news_item(article, fetched_at))
        .take(limit)
        .collect();
    if news.len() < received.min(limit) {
        log::warn!("Skipped articles without a usable title or date");
    }
    if news.is_empty() && received > 0 {
        return Err(NewsApiError::NoUsableHeadlines(received));
    }
    Ok(news)
}

/// Convert an article, or skip it if it has no usable title or date
fn to_news_item(article: NewsApiArticle, fetched_at: DateTime<Utc>) -> Option<NewsItem> {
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

    Some(NewsItem {
        headline,
        source,
        url: article.url,
        location,
        published_at,
        fetched_at,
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

    fn parse(json: &str, limit: usize) -> Result<Vec<NewsItem>, NewsApiError> {
        parse_headlines(serde_json::from_str(json).unwrap(), limit)
    }

    #[test]
    fn request_uses_documented_parameters_and_hides_the_key() {
        let client = NewsClient::new(ApiKey::parse("SECRET").unwrap()).unwrap();
        let request = client.headlines_request("us", 10).build().unwrap();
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
            news[0].published_at.to_rfc3339(),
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
    fn a_batch_shares_its_fetch_time_and_finds_cities_in_descriptions() {
        let news = parse(
            r#"{"status": "ok", "articles": [
                {"title": "One", "description": "Crews in Seattle",
                 "publishedAt": "2026-01-02T03:04:05Z"},
                {"title": "Two", "publishedAt": "2026-01-02T03:04:05Z"}
            ]}"#,
            10,
        )
        .unwrap();
        assert_eq!(news[0].fetched_at, news[1].fetched_at);
        assert_eq!(news[0].location.as_deref(), Some("Seattle, WA"));
        assert_eq!(news[1].location, None);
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
        let empty = parse(r#"{"status": "ok", "articles": []}"#, 10).unwrap();
        assert!(empty.is_empty());
        let unusable = parse(
            r#"{"status": "ok", "articles": [{"title": "No date"}]}"#,
            10,
        );
        assert!(matches!(unusable, Err(NewsApiError::NoUsableHeadlines(1))));
    }
}
