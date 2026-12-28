//! Data models for news, weather, and stocks

use chrono::{DateTime, Utc};

/// Longest remote text kept, in characters
const MAX_TEXT_CHARS: usize = 500;

/// Make remote text safe to show in a terminal.
///
/// Control characters become spaces, so the text cannot carry escape sequences,
/// and the length is capped.
pub fn clean_text(text: &str) -> String {
    let mut chars = text
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c });
    let mut cleaned: String = chars.by_ref().take(MAX_TEXT_CHARS).collect();
    if chars.next().is_some() {
        cleaned.push('…');
    }
    cleaned
}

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
    /// The alert check failed, so a missing alert does not mean there is none.
    /// Not persisted.
    pub alerts_unavailable: bool,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_text_removes_control_characters() {
        assert_eq!(
            clean_text("\u{1b}]52;c;AAAA\u{7}Snow\nexpected\u{9b}2J "),
            " ]52;c;AAAA Snow expected 2J"
        );
        assert_eq!(clean_text("Café – 72°F"), "Café – 72°F");
    }

    #[test]
    fn clean_text_caps_length() {
        let cleaned = clean_text(&"é".repeat(MAX_TEXT_CHARS + 1));
        assert_eq!(cleaned.chars().count(), MAX_TEXT_CHARS + 1);
        assert!(cleaned.ends_with('…'));
        assert_eq!(
            clean_text(&"a".repeat(MAX_TEXT_CHARS)).len(),
            MAX_TEXT_CHARS
        );
    }
}
