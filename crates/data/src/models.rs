//! Data models for news, weather, and stocks

use chrono::{DateTime, Utc};

/// Source of weather data context
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WeatherSource {
    /// Weather for user's default configured location
    #[default]
    Default,
    /// Weather extracted from news context
    NewsContext,
}

/// A news headline from NewsAPI
#[derive(Debug, Clone)]
pub struct NewsItem {
    pub headline: String,
    pub source: Option<String>,
    pub description: Option<String>,
    pub url: Option<String>,
    /// Location associated with this news item (for weather linking)
    pub location: Option<String>,
    pub published_at: DateTime<Utc>,
    pub fetched_at: DateTime<Utc>,
}

/// Weather data from OpenWeatherMap
#[derive(Debug, Clone)]
pub struct WeatherData {
    pub location: String,
    pub temperature: Option<f64>,
    pub condition: Option<String>,
    pub humidity: Option<i32>,
    pub wind_speed: Option<f64>,
    pub alert_title: Option<String>,
    pub alert_description: Option<String>,
    pub alert_severity: Option<String>,
    pub fetched_at: DateTime<Utc>,
}

/// Stock/index data from Tiingo
#[derive(Debug, Clone)]
pub struct StockData {
    pub symbol: String,
    pub name: Option<String>,
    pub price: Option<f64>,
    pub change_percent: Option<f64>,
    pub fetched_at: DateTime<Utc>,
}

/// Available stock for the stock browser
#[derive(Debug, Clone)]
pub struct AvailableStock {
    pub symbol: String,
    pub name: String,
    pub in_watchlist: bool,
}
