//! External API clients

pub mod company_mapping;
pub mod http;
pub mod location;
pub mod news;
pub mod stocks;
mod text_match;
pub mod weather;

use data::models::{NewsItem, StockData, WeatherData};

use http::HttpError;

/// Trait for news data providers
pub trait NewsProvider: Send + Sync {
    /// Fetch the current top headlines
    fn fetch_top_headlines(
        &self,
        country: &str,
        limit: usize,
    ) -> impl std::future::Future<Output = Result<Vec<NewsItem>, news::NewsApiError>> + Send;
}

/// Trait for weather data providers
pub trait WeatherProvider: Send + Sync {
    /// Fetch current weather for a location
    fn fetch_weather(
        &self,
        location: &str,
    ) -> impl std::future::Future<Output = Result<WeatherData, HttpError>> + Send;
}

/// Trait for stock data providers
pub trait StocksProvider: Send + Sync {
    /// Fetch stock data for multiple symbols
    fn fetch_stocks(
        &self,
        symbols: &[String],
    ) -> impl std::future::Future<Output = Result<Vec<StockData>, HttpError>> + Send;
}
