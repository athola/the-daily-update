//! Which stories concern the reader's own projects

use std::collections::BTreeMap;

use config::feed::GithubConfig;
use data::models::{NewsItem, Project};

use crate::interest::Text;

/// Languages whose names are letters or everyday words. In a headline they mostly mean
/// something else, so only a tag counts.
const EVERYDAY_NAMES: [&str; 18] = [
    "c",
    "crystal",
    "d",
    "dart",
    "elm",
    "go",
    "io",
    "julia",
    "move",
    "nix",
    "processing",
    "r",
    "ruby",
    "scala",
    "scratch",
    "shell",
    "swift",
    "v",
];

/// The reader's projects and the words that stand for them
#[derive(Debug, Clone)]
pub(crate) struct Projects {
    /// Words the reader chose, by project
    chosen: BTreeMap<String, Vec<String>>,
    all: Vec<(String, Vec<Word>)>,
}

#[derive(Debug, Clone)]
struct Word {
    name: String,
    /// Any of these in the text of a story will do
    spellings: Vec<String>,
}

impl Projects {
    pub fn new(config: &GithubConfig) -> Self {
        let mut projects = Self {
            chosen: config.projects.clone(),
            all: Vec::new(),
        };
        projects.set(&[]);
        projects
    }

    /// Replace the projects found on GitHub. The reader's own words win over GitHub's.
    pub fn set(&mut self, found: &[Project]) {
        let is_chosen = |name: &str| self.chosen.keys().any(|c| c.eq_ignore_ascii_case(name));
        let chosen = self.chosen.iter().map(|(name, words)| {
            let words = words.iter().map(|word| Word::anywhere(word));
            (name.clone(), without_repeats(words))
        });
        let found = found
            .iter()
            .filter(|project| !is_chosen(&project.name))
            .map(|project| {
                let words = project.words.iter().map(|word| Word::careful(word));
                (project.name.clone(), without_repeats(words))
            });
        self.all = chosen.chain(found).collect();
    }

    pub fn is_empty(&self) -> bool {
        self.all.iter().all(|(_, words)| words.is_empty())
    }

    /// The projects a story concerns, given all its copies, each with the words that say so
    pub(crate) fn in_story(&self, copies: &[&NewsItem]) -> Vec<String> {
        let texts: Vec<Text> = copies.iter().map(|i| Text::without_source(i)).collect();
        let matches = |word: &&Word| {
            let in_text = |spelling| texts.iter().any(|text| text.mentions(spelling));
            let is_tag = |tag: &String| tag.to_lowercase() == word.name;
            word.spellings.iter().any(|spelling| in_text(spelling))
                || copies.iter().flat_map(|item| &item.tags).any(is_tag)
        };
        self.all
            .iter()
            .filter_map(|(project, words)| {
                let words = words.iter().filter(matches);
                let words: Vec<&str> = words.map(|word| word.name.as_str()).collect();
                (!words.is_empty()).then(|| format!("{project} ({})", words.join(", ")))
            })
            .collect()
    }
}

/// A topic on GitHub often repeats the language
fn without_repeats(words: impl Iterator<Item = Word>) -> Vec<Word> {
    let mut kept: Vec<Word> = Vec::new();
    for word in words {
        if !kept.iter().any(|k| k.name == word.name) {
            kept.push(word);
        }
    }
    kept
}

impl Word {
    /// A word to look for in headlines as well as tags. GitHub writes "machine-learning"
    /// where a headline has a space.
    fn anywhere(word: &str) -> Self {
        let name = word.trim().to_lowercase();
        let mut spellings = vec![name.clone(), name.replace('-', " ")];
        spellings.dedup();
        spellings.retain(|spelling| !spelling.trim().is_empty());
        Self { name, spellings }
    }

    /// The same, unless it is likely to mean something else in a headline
    fn careful(word: &str) -> Self {
        let mut word = Self::anywhere(word);
        if EVERYDAY_NAMES.contains(&word.name.as_str()) {
            word.spellings.clear();
        }
        if word.name == "go" {
            word.spellings.push("golang".to_string());
        }
        word
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use data::test_helpers::create_test_news_item;

    fn project(name: &str, words: &[&str]) -> Project {
        Project {
            name: name.to_string(),
            words: words.iter().map(|w| w.to_string()).collect(),
        }
    }

    fn projects(chosen: &[(&str, &[&str])], found: &[Project]) -> Projects {
        let mut config = GithubConfig::default();
        for (name, words) in chosen {
            let words = words.iter().map(|w| w.to_string()).collect();
            config.projects.insert(name.to_string(), words);
        }
        let mut projects = Projects::new(&config);
        projects.set(found);
        projects
    }

    fn fits(projects: &Projects, headline: &str, tags: &[&str]) -> Vec<String> {
        let item = NewsItem {
            tags: tags.iter().map(|t| t.to_string()).collect(),
            ..create_test_news_item(headline)
        };
        projects.in_story(&[&item])
    }

    #[test]
    fn a_project_is_known_by_its_language_and_topics_but_not_its_name() {
        // The words of this name are in half of all headlines
        let projects = projects(
            &[],
            &[
                project("the-daily-update", &["Rust"]),
                project("notes", &["Python", "machine-learning"]),
            ],
        );
        for (headline, tags, expected) in [
            ("The daily update on trust", &[][..], &[][..]),
            ("Rust 2.0 is out", &[], &["the-daily-update (rust)"]),
            (
                "Machine learning in Rust",
                &["python"],
                &[
                    "the-daily-update (rust)",
                    "notes (python, machine-learning)",
                ],
            ),
        ] {
            assert_eq!(fits(&projects, headline, tags), expected, "{headline}");
        }
    }

    #[test]
    fn everyday_words_count_only_as_tags() {
        let projects = projects(&[], &[project("tool", &["Go", "C", "Shell"])]);
        for (headline, tags, expected) in [
            ("Where did the money go?", &[][..], &[][..]),
            ("C++ is not dead", &["c++"], &[]),
            ("Shell reports a loss", &[], &[]),
            ("A new scheduler", &["Go"], &["tool (go)"]),
            ("Writing golang services", &[], &["tool (go)"]),
        ] {
            assert_eq!(fits(&projects, headline, tags), expected, "{headline}");
        }
    }

    #[test]
    fn the_name_of_a_source_is_not_what_a_story_is_about() {
        let projects = projects(&[], &[project("reader", &["news", "hacker-news"])]);
        let story = |headline: &str| NewsItem {
            source: Some("Hacker News".to_string()),
            ..create_test_news_item(headline)
        };
        assert!(projects.in_story(&[&story("Bread baking")]).is_empty());
        let fits = projects.in_story(&[&story("A Hacker News reader")]);
        assert_eq!(fits, ["reader (news, hacker-news)"]);
    }

    #[test]
    fn a_word_given_twice_is_named_once() {
        let projects = projects(&[], &[project("app", &["Rust", "rust", "tui"])]);
        assert_eq!(fits(&projects, "Rust release", &[]), ["app (rust)"]);
    }

    #[test]
    fn the_readers_own_words_replace_those_from_github() {
        let projects = projects(
            &[
                ("App", &["go", "ratatui", " "]),
                ("secret", &["sqlite"]),
                ("old", &[]),
            ],
            &[project("app", &["Rust"]), project("old", &["Rust"])],
        );
        assert!(fits(&projects, "Rust release", &[]).is_empty());
        assert_eq!(fits(&projects, "Ready to go", &[]), ["App (go)"]);
        assert_eq!(fits(&projects, "SQLite tips", &[]), ["secret (sqlite)"]);
    }
}
