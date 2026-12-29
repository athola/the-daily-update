//! What the feed shows: where stories come from, and how they are ordered

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// The connector type that needs `NEWS_API_KEY`
pub const NEWSAPI: &str = "newsapi";

const MAX_STORIES_PER_CONNECTOR: usize = 100;

/// One `[[connectors]]` entry
#[derive(Clone, Serialize, Deserialize)]
pub struct ConnectorConfig {
    /// Which kind of connector this is, such as `hackernews` or `feed`
    #[serde(rename = "type", default)]
    pub kind: String,
    /// Name to show, and to store its stories under
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
    /// How much its stories count: 2 doubles their score, 0.5 halves it
    #[serde(default = "full_weight")]
    pub weight: f64,
    /// Most stories to take from it
    #[serde(default = "default_limit")]
    limit: usize,
    /// Settings that only this type of connector understands, and checks
    #[serde(flatten)]
    pub options: toml::Table,
}

fn enabled() -> bool {
    true
}

fn full_weight() -> f64 {
    1.0
}

fn default_limit() -> usize {
    30
}

impl ConnectorConfig {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            name: None,
            enabled: enabled(),
            weight: full_weight(),
            limit: default_limit(),
            options: toml::Table::new(),
        }
    }

    /// The connectors of someone who has not chosen any
    pub fn starter_set() -> Vec<Self> {
        [NEWSAPI, "hackernews", "lobsters"].map(Self::new).into()
    }

    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.kind)
    }

    pub fn limit(&self) -> usize {
        self.limit.clamp(1, MAX_STORIES_PER_CONNECTOR)
    }
}

impl fmt::Debug for ConnectorConfig {
    /// Names the options without their values, which can hold tokens
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectorConfig")
            .field("kind", &self.kind)
            .field("name", &self.name())
            .field("enabled", &self.enabled)
            .field("weight", &self.weight)
            .field("limit", &self.limit)
            .field("options", &self.options.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// What the reader wants more and less of
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct InterestsConfig {
    /// Words that hide a story
    pub mute: Vec<String>,
    /// Words and how much they matter. A negative weight pushes stories down.
    pub topics: BTreeMap<String, f64>,
}

/// The projects that the projects view looks for in the news
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GithubConfig {
    /// Whose public repositories to use
    pub user: Option<String>,
    /// Words to look for, by project. They replace the language and topics that GitHub has
    /// for it, and an empty list leaves it out.
    pub projects: BTreeMap<String, Vec<String>>,
}

impl GithubConfig {
    pub fn user(&self) -> Option<&str> {
        let user = self.user.as_deref()?.trim();
        (!user.is_empty()).then_some(user)
    }

    /// Whether there is anything to show in the projects view
    pub fn is_set(&self) -> bool {
        self.user().is_some() || self.projects.values().any(|words| !words.is_empty())
    }
}

/// How the feed is ordered
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RankingConfig {
    /// 0 orders by interests alone, 1 by how fast stories take off
    pub virality: f64,
    /// Hours in which a story loses half its score
    pub half_life_hours: f64,
    /// 0 ignores repetition, 1 spreads similar stories and sources far apart
    pub diversity: f64,
    /// Share of places kept for popular stories outside the reader's interests
    pub explore: f64,
}

impl Default for RankingConfig {
    fn default() -> Self {
        Self {
            virality: 0.5,
            half_life_hours: 24.0,
            diversity: 0.3,
            explore: 0.1,
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::settings::Config;

    #[test]
    fn github_is_set_by_a_user_or_by_words_for_a_project() {
        for (text, user, is_set) in [
            ("", None, false),
            ("[github]\nuser = ' '", None, false),
            ("[github]\nuser = ' ana '", Some("ana"), true),
            ("[github.projects]\napp = []", None, false),
            ("[github.projects]\napp = ['tui']", None, true),
        ] {
            let github = toml::from_str::<Config>(text).unwrap().github;
            assert_eq!((github.user(), github.is_set()), (user, is_set), "{text}");
        }
    }

    #[test]
    fn a_connector_needs_only_a_type_and_keeps_its_own_options() {
        let text = r#"
            [[connectors]]
            type = "hackernews"

            [[connectors]]
            type = "feed"
            name = "LWN"
            weight = 2
            limit = 5000
            url = "https://lwn.net/headlines/rss"
            headers = { Authorization = "SECRET" }
        "#;
        let config: Config = toml::from_str(text).unwrap();
        let [hn, lwn] = config.connectors.as_slice() else {
            panic!("{config:?}");
        };
        assert_eq!(
            (hn.name(), hn.enabled, hn.limit()),
            ("hackernews", true, 30)
        );
        assert_eq!((lwn.name(), lwn.weight, lwn.limit()), ("LWN", 2.0, 100));
        assert!(!format!("{config:?}").contains("SECRET"));

        let saved = toml::to_string_pretty(&config).unwrap();
        let restored: Config = toml::from_str(&saved).unwrap();
        assert_eq!(restored.connectors[1].options, lwn.options);
        assert_eq!(restored.connectors[1].name(), "LWN");
    }
}
