//! External API clients

pub mod company_mapping;
pub mod github;
pub mod http;
pub mod location;
pub mod news;
pub mod stocks;
#[cfg(any(test, feature = "test-helpers"))]
pub mod test_server;
mod text_match;
pub mod weather;

use data::models::{StockData, WeatherData};

use http::HttpError;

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
