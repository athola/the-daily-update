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
        .trim_matches(|c: char| c.is_whitespace() || c.is_control())
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c });
    let mut cleaned: String = chars.by_ref().take(MAX_TEXT_CHARS).collect();
    if chars.next().is_some() {
        cleaned.push('…');
    }
    cleaned
}

/// A story as a connector delivers it
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Story {
    /// The source's own name for the story. Left empty, its URL or headline is used.
    pub id: String,
    pub headline: String,
    pub source: Option<String>,
    pub url: Option<String>,
    /// US city the story names, if any
    pub location: Option<String>,
    pub tags: Vec<String>,
    /// Points or votes, if the source counts them
    pub score: Option<u32>,
    pub comments: Option<u32>,
    pub published_at: Option<DateTime<Utc>>,
}

/// A project of the reader's
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Project {
    pub name: String,
    /// What it is about: its main language and its topics
    pub words: Vec<String>,
}

/// A story in the feed
#[derive(Debug, Clone, PartialEq)]
pub struct NewsItem {
    /// Name of the connector that delivered it
    pub connector: String,
    /// Identifies the story within its connector
    pub id: String,
    pub headline: String,
    pub source: Option<String>,
    pub url: Option<String>,
    /// US city the story names, if any
    pub location: Option<String>,
    pub tags: Vec<String>,
    /// Points or votes, if the source counts them
    pub score: Option<u32>,
    pub comments: Option<u32>,
    pub published_at: DateTime<Utc>,
    /// Whether the source gave the date. If not, it is when the story was first seen.
    pub dated: bool,
    pub fetched_at: DateTime<Utc>,
    /// How the story stood some time before `fetched_at`, if it was seen then
    pub earlier: Option<Snapshot>,
}

/// A story's popularity at one moment
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub at: DateTime<Utc>,
    pub engagement: f64,
}

/// Points plus half the comments, the share lobste.rs gives them. None if the source
/// counts neither.
pub fn engagement(score: Option<u32>, comments: Option<u32>) -> Option<f64> {
    if score.is_none() && comments.is_none() {
        return None;
    }
    let count = |n: Option<u32>| f64::from(n.unwrap_or(0));
    Some(count(score) + count(comments) / 2.0)
}

/// Most tags kept of a story. The ranking compares them with each other.
pub const MAX_TAGS: usize = 20;

impl NewsItem {
    /// Add what the connector does not know: its name in the config, and the time
    pub fn new(story: Story, connector: &str, fetched_at: DateTime<Utc>) -> Self {
        let id = if story.id.is_empty() {
            story.url.clone().unwrap_or_else(|| story.headline.clone())
        } else {
            story.id
        };
        Self {
            connector: connector.to_string(),
            id,
            headline: story.headline,
            source: story.source,
            url: story.url,
            location: story.location,
            tags: story.tags.into_iter().take(MAX_TAGS).collect(),
            score: story.score,
            comments: story.comments,
            published_at: story.published_at.unwrap_or(fetched_at),
            dated: story.published_at.is_some(),
            fetched_at,
            earlier: None,
        }
    }

    pub fn engagement(&self) -> Option<f64> {
        engagement(self.score, self.comments)
    }
}

/// Weather data from OpenWeatherMap
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherData {
    pub location: String,
    pub temperature: Option<f64>,
    pub condition: Option<String>,
    pub humidity: Option<i32>,
    pub wind_speed: Option<f64>,
    pub alert_title: Option<String>,
    pub alert_description: Option<String>,
    pub alert_severity: Option<String>,
    /// The alert check failed, so a missing alert does not mean there is none
    pub alerts_unavailable: bool,
    pub fetched_at: DateTime<Utc>,
}

/// Stock/index data from Tiingo
#[derive(Debug, Clone, PartialEq)]
pub struct StockData {
    pub symbol: String,
    pub name: Option<String>,
    pub price: Option<f64>,
    pub change_percent: Option<f64>,
    pub fetched_at: DateTime<Utc>,
}

impl StockData {
    /// The company name, unless it is only the symbol standing in for one
    pub fn company_name(&self) -> Option<&str> {
        self.name.as_deref().filter(|name| *name != self.symbol)
    }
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
            "]52;c;AAAA Snow expected 2J"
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

    #[test]
    fn a_story_keeps_only_its_first_tags() {
        let story = Story {
            tags: (0..1000).map(|n| n.to_string()).collect(),
            ..crate::test_helpers::create_test_story("Tagged")
        };
        let item = NewsItem::new(story, "feed", Utc::now());
        assert_eq!(item.tags.len(), MAX_TAGS);
        assert_eq!(item.tags[0], "0");
    }
}
