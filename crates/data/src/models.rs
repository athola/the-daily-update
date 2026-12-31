//! Data models for news, weather, and stocks

use std::collections::{HashMap, HashSet};

use jiff::Timestamp;

/// Longest remote text kept, in characters
const MAX_TEXT_CHARS: usize = 500;

/// Longest link or id kept, in characters. Browsers and sites seldom accept longer links.
const MAX_LINK_CHARS: usize = 2048;

/// Make remote text safe to show in a terminal.
///
/// Control characters become spaces, so the text cannot carry escape sequences,
/// and the length is capped.
pub fn clean_text(text: &str) -> String {
    clean(text, MAX_TEXT_CHARS)
}

fn clean(text: &str, max_chars: usize) -> String {
    let mut chars = text
        .trim_matches(|c: char| c.is_whitespace() || c.is_control())
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c });
    let mut cleaned: String = chars.by_ref().take(max_chars).collect();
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
    pub published_at: Option<Timestamp>,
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
    pub published_at: Timestamp,
    /// Whether the source gave the date. If not, it is when the story was first seen.
    pub dated: bool,
    pub fetched_at: Timestamp,
    /// How the story stood some time before `fetched_at`, if it was seen then
    pub earlier: Option<Snapshot>,
}

/// A story's popularity at one moment
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Snapshot {
    pub at: Timestamp,
    pub score: Option<u32>,
    pub comments: Option<u32>,
}

/// Most tags kept of a story. The ranking compares them with each other.
pub(crate) const MAX_TAGS: usize = 20;

impl NewsItem {
    /// Who published it, or the connector if that is not known
    pub fn publisher(&self) -> &str {
        self.source.as_deref().unwrap_or(&self.connector)
    }

    /// Add what the connector does not know, its name in the config and the time, and make
    /// the text safe
    pub fn new(story: Story, connector: &str, fetched_at: Timestamp) -> Self {
        let headline = clean_text(&story.headline);
        // Shortened or changed, a link would lead elsewhere
        let is_usable =
            |url: &String| url.chars().count() <= MAX_LINK_CHARS && !url.contains(char::is_control);
        let id = [Some(&story.id), story.url.as_ref()]
            .into_iter()
            .flatten()
            .map(|id| clean(id, MAX_LINK_CHARS))
            .find(|id| !id.is_empty())
            .unwrap_or_else(|| headline.clone());
        Self {
            connector: connector.to_string(),
            id,
            headline,
            source: story.source.map(|source| clean_text(&source)),
            url: story.url.filter(is_usable),
            location: story.location,
            tags: story
                .tags
                .iter()
                .map(|tag| clean_text(tag))
                .filter(|tag| !tag.is_empty())
                .take(MAX_TAGS)
                .collect(),
            score: story.score,
            comments: story.comments,
            published_at: story.published_at.unwrap_or(fetched_at),
            dated: story.published_at.is_some(),
            fetched_at,
            earlier: None,
        }
    }

    /// The items for all stories of one fetch. Entries that share an id, such as those of
    /// one page of release notes, are told apart by their headlines.
    pub fn batch(stories: Vec<Story>, connector: &str, fetched_at: Timestamp) -> Vec<Self> {
        let mut items: Vec<Self> = stories
            .into_iter()
            .map(|story| Self::new(story, connector, fetched_at))
            .collect();
        let mut uses: HashMap<String, usize> = HashMap::new();
        for item in &items {
            *uses.entry(item.id.clone()).or_default() += 1;
        }
        for item in &mut items {
            if uses[&item.id] > 1 {
                item.id = format!("{} {}", item.id, item.headline);
            }
        }
        // What is left is the same entry sent twice
        let mut seen = HashSet::new();
        items.retain(|item| seen.insert(item.id.clone()));
        items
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
    pub alerts: Alerts,
    pub fetched_at: Timestamp,
}

/// What is known about official weather alerts for a place
#[derive(Debug, Clone, Default, PartialEq)]
pub enum Alerts {
    #[default]
    None,
    /// The check failed, so there can be one
    Unknown,
    /// The most severe one
    Active(Alert),
}

impl Alerts {
    pub fn active(&self) -> Option<&Alert> {
        match self {
            Self::Active(alert) => Some(alert),
            Self::None | Self::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Alert {
    pub title: String,
    /// Empty if there is none
    pub description: String,
    /// Extreme, Severe, Moderate, Minor or Unknown
    pub severity: String,
}

/// Stock/index data from Tiingo
#[derive(Debug, Clone, PartialEq)]
pub struct StockData {
    pub symbol: String,
    pub name: Option<String>,
    pub price: Option<f64>,
    pub change_percent: Option<f64>,
    pub fetched_at: Timestamp,
}

impl StockData {
    /// The company name, unless it is only the symbol standing in for one
    pub fn company_name(&self) -> Option<&str> {
        self.name.as_deref().filter(|name| *name != self.symbol)
    }
}

/// The stocks to show prices of
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Watchlist {
    /// In display order
    pub symbols: Vec<String>,
    /// Symbols that the user removed, so headlines don't add them back
    pub dismissed: Vec<String>,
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
    fn text_from_any_connector_is_made_safe() {
        let story = Story {
            id: "a\u{1b}b".to_string(),
            source: Some("Site\u{7}".to_string()),
            url: Some("https://a.example/\u{1b}[2J".to_string()),
            tags: vec!["x\u{1b}".to_string(), " ".to_string()],
            ..crate::test_helpers::create_test_story("a\u{1b}[2Jb")
        };
        let item = NewsItem::new(story, "feed", Timestamp::now());
        assert_eq!(item.id, "a b");
        assert_eq!(item.headline, "a [2Jb");
        assert_eq!(item.source.as_deref(), Some("Site"));
        assert_eq!(item.tags, ["x"]);
        assert_eq!(item.url, None);

        let story = |length: usize| Story {
            url: Some("u".repeat(length)),
            ..crate::test_helpers::create_test_story("Long link")
        };
        for (length, kept) in [(MAX_LINK_CHARS, true), (MAX_LINK_CHARS + 1, false)] {
            let item = NewsItem::new(story(length), "feed", Timestamp::now());
            assert_eq!(item.url.is_some(), kept, "{length}");
            assert!(item.id.chars().count() <= MAX_LINK_CHARS + 1);
        }
    }

    #[test]
    fn stories_that_share_a_link_are_told_apart() {
        let story = |headline: &str, url: &str| Story {
            url: Some(url.to_string()),
            ..crate::test_helpers::create_test_story(headline)
        };
        let ids = |stories: &[Story]| -> Vec<String> {
            let items = NewsItem::batch(stories.to_vec(), "feed", Timestamp::now());
            items.into_iter().map(|item| item.id).collect()
        };
        let stories = [
            story("1.1", "/releases"),
            story("1.0", "/releases"),
            story("1.0", "/releases"),
            story("Post", "/post"),
        ];
        assert_eq!(ids(&stories), ["/releases 1.1", "/releases 1.0", "/post"]);
        // Alone, an edited headline does not make a new story
        assert_eq!(ids(&stories[..1]), ["/releases"]);
    }

    #[test]
    fn a_story_keeps_only_its_first_tags() {
        let story = Story {
            tags: (0..1000).map(|n| n.to_string()).collect(),
            ..crate::test_helpers::create_test_story("Tagged")
        };
        let item = NewsItem::new(story, "feed", Timestamp::now());
        assert_eq!(item.tags.len(), MAX_TAGS);
        assert_eq!(item.tags[0], "0");
    }
}
