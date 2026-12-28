//! Shared test helper functions for creating sample data.
//!
//! Available when the `test-helpers` feature is enabled or during testing.
//! Downstream crates can use these by adding `data` as a dev-dependency
//! with the `test-helpers` feature.

use chrono::Utc;

use crate::models::{NewsItem, StockData, WeatherData};

pub fn create_test_news_item(headline: &str) -> NewsItem {
    NewsItem {
        headline: headline.to_string(),
        source: Some("Test Source".to_string()),
        description: Some("Test description".to_string()),
        url: Some("https://example.com".to_string()),
        location: None,
        published_at: Utc::now(),
        fetched_at: Utc::now(),
    }
}

pub fn create_test_weather_data(location: &str) -> WeatherData {
    WeatherData {
        location: location.to_string(),
        temperature: Some(72.5),
        condition: Some("Sunny".to_string()),
        humidity: Some(50),
        wind_speed: Some(10.0),
        alert_title: None,
        alert_description: None,
        alert_severity: None,
        alerts_unavailable: false,
        fetched_at: Utc::now(),
    }
}

pub fn create_test_stock_data(symbol: &str) -> StockData {
    StockData {
        symbol: symbol.to_string(),
        name: Some(format!("{} Inc.", symbol)),
        price: Some(150.0),
        change_percent: Some(1.5),
        fetched_at: Utc::now(),
    }
}
