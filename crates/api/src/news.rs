//! NewsAPI client for fetching top headlines

use chrono::{DateTime, NaiveDate, Utc};
use data::models::NewsItem;
use reqwest::Client;
use serde::Deserialize;
use thiserror::Error;

use crate::location::extract_location_from_news;
use crate::ApiKey;

const NEWS_API_BASE_URL: &str = "https://newsapi.org/v2";

#[derive(Debug, Error)]
pub enum NewsApiError {
    #[error("HTTP request failed: {0}")]
    RequestFailed(#[from] reqwest::Error),

    #[error("API error: {0}")]
    ApiError(String),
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
    source: NewsApiSource,
    title: String,
    description: Option<String>,
    url: String,
    #[serde(rename = "publishedAt")]
    published_at: String,
}

/// Source information from NewsAPI
#[derive(Debug, Deserialize)]
struct NewsApiSource {
    name: String,
}

/// Client for interacting with NewsAPI
pub struct NewsClient {
    api_key: ApiKey,
    client: Client,
}

impl NewsClient {
    /// Create a new NewsAPI client with the provided API key
    pub fn new(api_key: ApiKey) -> Result<Self, reqwest::Error> {
        Ok(Self {
            api_key,
            client: crate::http_client()?,
        })
    }
}

impl std::str::FromStr for NewsClient {
    type Err = Box<dyn std::error::Error + Send + Sync>;

    fn from_str(api_key: &str) -> Result<Self, Self::Err> {
        let key: ApiKey = api_key.parse()?;
        Ok(Self::new(key)?)
    }
}

impl crate::NewsProvider for NewsClient {
    /// Fetch top headlines with optional date filtering
    ///
    /// # Arguments
    /// * `country` - Optional country code (e.g., "us", "gb")
    /// * `category` - Optional category (e.g., "business", "technology")
    /// * `page_size` - Optional number of results to return (max 100)
    /// * `from_date` - Optional date to filter articles from (inclusive)
    async fn fetch_top_headlines_with_date(
        &self,
        country: Option<&str>,
        category: Option<&str>,
        page_size: Option<u32>,
        from_date: Option<NaiveDate>,
    ) -> Result<Vec<NewsItem>, NewsApiError> {
        let url = format!("{}/top-headlines", NEWS_API_BASE_URL);

        let mut request = self
            .client
            .get(&url)
            .header("X-Api-Key", self.api_key.as_str());

        // Add query parameters
        if let Some(country) = country {
            request = request.query(&[("country", country)]);
        }
        if let Some(category) = category {
            request = request.query(&[("category", category)]);
        }
        if let Some(page_size) = page_size {
            request = request.query(&[("pageSize", page_size.to_string())]);
        }
        if let Some(date) = from_date {
            request = request.query(&[("from", date.format("%Y-%m-%d").to_string())]);
        }

        let response = request.send().await?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response
                .text()
                .await
                .unwrap_or_else(|e| format!("<body unreadable: {}>", e));
            return Err(NewsApiError::ApiError(format!("HTTP {}: {}", status, body)));
        }

        let api_response: NewsApiResponse = response.json().await?;

        // Check if the API returned an error
        if api_response.status != "ok" {
            let error_msg = api_response
                .message
                .unwrap_or_else(|| "Unknown API error".to_string());
            return Err(NewsApiError::ApiError(error_msg));
        }

        // Convert API articles to NewsItem
        let articles = api_response.articles.unwrap_or_default();
        let fetched_at = Utc::now();
        let mut news_items = Vec::new();

        for article in articles {
            // Parse the published_at timestamp
            let published_at = match DateTime::parse_from_rfc3339(&article.published_at) {
                Ok(dt) => dt.with_timezone(&Utc),
                Err(e) => {
                    // Skip articles with invalid timestamps
                    eprintln!(
                        "Failed to parse timestamp '{}': {}",
                        article.published_at, e
                    );
                    continue;
                }
            };

            // Extract location: prioritize source HQ, then headline, then description
            let location = extract_location_from_news(
                &article.title,
                article.description.as_deref(),
                Some(&article.source.name),
            );

            news_items.push(NewsItem {
                headline: article.title,
                source: Some(article.source.name),
                description: article.description,
                url: Some(article.url),
                location,
                published_at,
                fetched_at,
            });
        }

        Ok(news_items)
    }
}
