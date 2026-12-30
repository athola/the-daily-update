//! How well a story matches what the reader asked for

use config::feed::InterestsConfig;
use data::models::NewsItem;

#[derive(Debug, Clone)]
pub(crate) struct Interests {
    /// Topics as written and in lower case, with their weights
    topics: Vec<(String, String, f64)>,
    mute: Vec<String>,
}

pub(crate) struct Interest {
    /// From 0 for unwanted, through 0.5 for no opinion, to 1
    pub level: f64,
    /// The topics that matched, wanted or not
    pub topics: Vec<String>,
}

impl Interests {
    pub fn new(config: &InterestsConfig) -> Self {
        let is_set = |word: &str| !word.trim().is_empty();
        Self {
            topics: config
                .topics
                .iter()
                .filter(|(topic, weight)| is_set(topic) && weight.is_finite())
                .map(|(topic, weight)| (topic.clone(), topic.trim().to_lowercase(), *weight))
                .collect(),
            mute: config
                .mute
                .iter()
                .filter(|word| is_set(word))
                .map(|word| word.trim().to_lowercase())
                .collect(),
        }
    }

    pub(crate) fn has_topics(&self) -> bool {
        !self.topics.is_empty()
    }

    pub(crate) fn mutes(&self, item: &NewsItem) -> bool {
        let text = Text::of(item);
        self.mute.iter().any(|word| text.mentions(word))
    }

    /// Interest in a story, given all its copies. The first topic that matches counts
    /// most, so a headline full of keywords does not win by that alone.
    pub(crate) fn in_story(&self, copies: &[&NewsItem]) -> Interest {
        let texts: Vec<Text> = copies.iter().map(|item| Text::of(item)).collect();
        let mut sum = 0.0;
        let mut topics = Vec::new();
        for (name, topic, weight) in &self.topics {
            if texts.iter().any(|text| text.mentions(topic)) {
                sum += weight;
                topics.push(name.clone());
            }
        }
        let strength = (1.0 - (-f64::abs(sum)).exp()).copysign(sum);
        Interest {
            level: (1.0 + strength) / 2.0,
            topics,
        }
    }
}

/// The parts of a story that say what it is about, in lower case
pub(crate) struct Text(Vec<String>);

impl Text {
    pub fn of(item: &NewsItem) -> Self {
        let mut text = Self::without_source(item);
        text.0.extend(item.source.iter().map(|s| s.to_lowercase()));
        text
    }

    /// A story on Hacker News is not about hackers or news
    pub(crate) fn without_source(item: &NewsItem) -> Self {
        let parts = std::iter::once(&item.headline).chain(&item.tags);
        Self(parts.map(|text| text.to_lowercase()).collect())
    }

    pub fn mentions(&self, word: &str) -> bool {
        self.0.iter().any(|text| contains_word(text, word))
    }
}

/// Find a word or phrase that is not part of a longer word: "rust" is not in "trust", and
/// "c" is not in "c++". A symbol at its edge ends it, so "c++" is in "c++20".
fn contains_word(text: &str, word: &str) -> bool {
    let continues = |c: char| {
        word.ends_with(char::is_alphanumeric) && c.is_alphanumeric()
            || word.ends_with(char::is_alphabetic) && "+#".contains(c)
    };
    text.match_indices(word).any(|(start, _)| {
        let in_longer_word = word.starts_with(char::is_alphanumeric)
            && text[..start].ends_with(char::is_alphanumeric);
        !in_longer_word && !text[start + word.len()..].starts_with(continues)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_whole_words_match() {
        for (text, word, found) in [
            ("why rust's async is hard", "rust", true),
            ("anti-trust and rustling", "rust", false),
            ("trust in rust", "rust", true),
            ("c++ is not c", "c++", true),
            ("c++ is not c", "c", true),
            ("c++ is fine", "c", false),
            ("c# is fine", "c", false),
            ("c++20 modules", "c++", true),
            ("asp.net core 11", ".net", true),
            (".network", ".net", false),
            ("c#14 features", "c#", true),
            ("objc++ code", "c++", false),
            ("machine learning", "machine learning", true),
            ("über-café", "café", true),
        ] {
            assert_eq!(contains_word(text, word), found, "{word} in {text}");
        }
    }
}
