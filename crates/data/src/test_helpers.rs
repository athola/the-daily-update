//! Shared test helper functions for creating sample data.
//!
//! Available when the `test-helpers` feature is enabled or during testing.
//! Downstream crates can use these by adding `data` as a dev-dependency
//! with the `test-helpers` feature.

use jiff::Timestamp;

use crate::models::{NewsItem, StockData, Story, WeatherData};

pub fn create_test_news_item(headline: &str) -> NewsItem {
    let story = Story {
        source: Some("Test Source".to_string()),
        url: Some("https://example.com".to_string()),
        published_at: Some(Timestamp::now()),
        ..create_test_story(headline)
    };
    NewsItem::new(story, "newsapi", Timestamp::now())
}

/// A story with nothing but a headline
pub fn create_test_story(headline: &str) -> Story {
    Story {
        headline: headline.to_string(),
        ..Story::default()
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
        fetched_at: Timestamp::now(),
    }
}

pub fn create_test_stock_data(symbol: &str) -> StockData {
    StockData {
        symbol: symbol.to_string(),
        name: Some(format!("{} Inc.", symbol)),
        price: Some(150.0),
        change_percent: Some(1.5),
        fetched_at: Timestamp::now(),
    }
}
