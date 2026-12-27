//! External API clients

pub mod company_mapping;
pub mod location;
pub mod news;
pub mod stocks;
pub mod weather;

use std::time::Duration;

use chrono::NaiveDate;
use data::models::{NewsItem, StockData, WeatherData};
use thiserror::Error;

const USER_AGENT: &str = concat!(
    "TheDailyUpdate/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/athola/the-daily-update)"
);

/// HTTP client configuration shared by all providers
fn http_client() -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(30))
        .build()
}

/// Trait for news data providers
pub trait NewsProvider {
    /// Fetch top headlines, optionally filtered by date
    fn fetch_top_headlines_with_date(
        &self,
        country: Option<&str>,
        category: Option<&str>,
        page_size: Option<u32>,
        from_date: Option<NaiveDate>,
    ) -> impl std::future::Future<Output = Result<Vec<NewsItem>, news::NewsApiError>> + Send;
}

/// Trait for weather data providers
pub trait WeatherProvider {
    /// Fetch current weather for a location
    fn fetch_weather(
        &self,
        location: &str,
    ) -> impl std::future::Future<Output = Result<WeatherData, weather::WeatherApiError>> + Send;
}

/// Trait for stock data providers
pub trait StocksProvider {
    /// Fetch stock data for multiple symbols
    fn fetch_stocks(
        &self,
        symbols: &[String],
    ) -> impl std::future::Future<Output = Result<Vec<StockData>, stocks::StocksApiError>> + Send;
}

/// Error type for API key validation
#[derive(Debug, Error)]
pub enum ApiKeyError {
    #[error("API key cannot be empty")]
    Empty,
    #[error("API key contains invalid characters")]
    InvalidCharacters,
}

/// A validated API key wrapper
///
/// Provides type safety and validation for API keys used across
/// all API clients (news, weather, stocks).
pub struct ApiKey(String);

impl std::str::FromStr for ApiKey {
    type Err = ApiKeyError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let key = s.trim().to_string();

        if key.is_empty() {
            return Err(ApiKeyError::Empty);
        }

        // Basic validation: alphanumeric, hyphens, and underscores only
        if !key
            .chars()
            .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            return Err(ApiKeyError::InvalidCharacters);
        }

        Ok(Self(key))
    }
}

impl ApiKey {
    /// Get the key as a string slice
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_key_is_trimmed_and_accepted() {
        let key: ApiKey = " abc123-def_456 ".parse().unwrap();
        assert_eq!(key.as_str(), "abc123-def_456");
    }

    #[test]
    fn blank_keys_are_rejected() {
        for blank in ["", "   "] {
            assert!(matches!(blank.parse::<ApiKey>(), Err(ApiKeyError::Empty)));
        }
    }

    #[test]
    fn invalid_characters_are_rejected() {
        assert!(matches!(
            "abc!@#def".parse::<ApiKey>(),
            Err(ApiKeyError::InvalidCharacters)
        ));
    }
}
