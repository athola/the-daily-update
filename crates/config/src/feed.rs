//! What the feed shows: where stories come from, and how they are ordered

use serde::ser::SerializeMap;
use serde::{Deserialize, Serialize, Serializer};
use std::collections::BTreeMap;
use std::fmt;
use toml::{Table, Value};

/// The connector type that needs `NEWS_API_KEY`
pub const NEWSAPI: &str = "newsapi";

const MAX_STORIES_PER_CONNECTOR: usize = 100;
const MAX_WEIGHT: f64 = 100.0;

/// The settings that every connector has, and what each must be
const COMMON_SETTINGS: [(&str, &str); 5] = [
    ("type", "text"),
    ("name", "text"),
    ("enabled", "true or false"),
    ("weight", "a number"),
    ("limit", "a whole number above 0"),
];

/// One `[[connectors]]` entry.
///
/// Any table can be read as one, so that a mistake in an entry does not stop the app.
#[derive(Clone, Deserialize)]
#[serde(from = "Table")]
pub struct ConnectorConfig {
    /// Which kind of connector this is, such as `hackernews` or `feed`
    pub kind: String,
    /// Name to show, and to store its stories under
    name: Option<String>,
    pub enabled: bool,
    /// How much its stories count: 2 doubles their score, 0.5 halves it
    weight: f64,
    /// Most stories to take from it
    limit: usize,
    /// Settings that only this type of connector understands, and checks
    pub options: Table,
    /// Common settings whose values cannot be used, kept so that saving does not lose them
    unusable: Table,
}

impl From<Table> for ConnectorConfig {
    fn from(mut table: Table) -> Self {
        let mut config = Self::new("");
        let mut unusable = Table::new();
        let mut read = |key: &str, set: &mut dyn FnMut(&Value) -> Option<()>| {
            if let Some(value) = table.remove(key) {
                if set(&value).is_none() {
                    unusable.insert(key.to_string(), value);
                }
            }
        };
        read("type", &mut |value| {
            config.kind = value.as_str()?.to_string();
            Some(())
        });
        read("name", &mut |value| {
            let name = value.as_str().filter(|name| !name.trim().is_empty())?;
            config.name = Some(name.to_string());
            Some(())
        });
        read("enabled", &mut |value| {
            config.enabled = value.as_bool()?;
            Some(())
        });
        read("weight", &mut |value| {
            let whole = value.as_integer().map(|weight| weight as f64);
            config.weight = value.as_float().or(whole)?;
            Some(())
        });
        read("limit", &mut |value| {
            let limit = usize::try_from(value.as_integer()?).ok();
            config.limit = limit.filter(|limit| *limit > 0)?;
            Some(())
        });
        config.options = table;
        config.unusable = unusable;
        config
    }
}

impl Serialize for ConnectorConfig {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let common = [
            ("type", Some(Value::from(self.kind.as_str()))),
            ("name", self.name.as_deref().map(Value::from)),
            ("enabled", Some(Value::from(self.enabled))),
            ("weight", Some(Value::from(self.weight))),
            ("limit", Some(Value::from(self.limit as i64))),
        ];
        let mut map = serializer.serialize_map(None)?;
        for (key, value) in common {
            if let Some(value) = self.unusable.get(key).cloned().or(value) {
                map.serialize_entry(key, &value)?;
            }
        }
        for (key, value) in &self.options {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

impl ConnectorConfig {
    pub fn new(kind: &str) -> Self {
        Self {
            kind: kind.to_string(),
            name: None,
            enabled: true,
            weight: 1.0,
            limit: 30,
            options: Table::new(),
            unusable: Table::new(),
        }
    }

    /// The connectors of someone who has not chosen any
    pub fn starter_set() -> Vec<Self> {
        [NEWSAPI, "hackernews", "lobsters"].map(Self::new).into()
    }

    /// Whether its error messages can hold the words of a program or server that the reader
    /// added, which nobody else should see. A type counts until it is known here to be safe.
    pub fn has_private_errors(&self) -> bool {
        !matches!(
            self.kind.as_str(),
            NEWSAPI | "hackernews" | "lobsters" | "feed"
        )
    }

    pub fn name(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.kind)
    }

    pub fn weight(&self) -> f64 {
        if self.weight.is_nan() {
            1.0
        } else {
            self.weight.clamp(0.0, MAX_WEIGHT)
        }
    }

    pub fn limit(&self) -> usize {
        self.limit.min(MAX_STORIES_PER_CONNECTOR)
    }

    /// Which common settings cannot be used, and what they must be. Never the values:
    /// a misplaced one may be a token.
    pub fn problem(&self) -> Option<String> {
        let problems: Vec<String> = COMMON_SETTINGS
            .iter()
            .filter(|(key, _)| self.unusable.contains_key(*key))
            .map(|(key, expected)| format!("`{key}` must be {expected}"))
            .collect();
        (!problems.is_empty()).then(|| problems.join(", "))
    }

    pub(crate) fn has_usable_name(&self) -> bool {
        !self.unusable.contains_key("name")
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
            .field("unusable", &self.unusable.keys().collect::<Vec<_>>())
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
        assert_eq!((lwn.name(), lwn.weight(), lwn.limit()), ("LWN", 2.0, 100));
        assert!(!format!("{config:?}").contains("SECRET"));

        let saved = toml::to_string_pretty(&config).unwrap();
        let restored: Config = toml::from_str(&saved).unwrap();
        assert_eq!(restored.connectors[1].options, lwn.options);
        assert_eq!(restored.connectors[1].name(), "LWN");
    }

    #[test]
    fn a_mistake_in_an_entry_is_named_and_saved_as_it_was() {
        let text = r#"
            [[connectors]]
            type = "feed"
            name = " "
            enabled = "no"
            weight = "SECRET"
            limit = -1
            url = "https://a.example"

            [[connectors]]
            type = 5
        "#;
        let config: Config = toml::from_str(text).unwrap();
        assert_eq!(
            config.connectors[0].problem().unwrap(),
            "`name` must be text, `enabled` must be true or false, `weight` must be a \
             number, `limit` must be a whole number above 0"
        );
        assert_eq!(
            config.connectors[1].problem().unwrap(),
            "`type` must be text"
        );
        assert!(!format!("{config:?}").contains("SECRET"));

        let saved: toml::Table = toml::to_string(&config).unwrap().parse().unwrap();
        let mistaken = &saved["connectors"][0];
        assert_eq!(mistaken["enabled"].as_str(), Some("no"));
        assert_eq!(mistaken["weight"].as_str(), Some("SECRET"));
        assert_eq!(mistaken["limit"].as_integer(), Some(-1));
        assert_eq!(mistaken["url"].as_str(), Some("https://a.example"));
        assert_eq!(saved["connectors"][1]["type"].as_integer(), Some(5));
    }

    #[test]
    fn a_weight_is_kept_within_limits() {
        for (typed, used) in [
            ("nan", 1.0),
            ("-1", 0.0),
            ("0.5", 0.5),
            ("3", 3.0),
            ("inf", 100.0),
        ] {
            let text = format!("[[connectors]]\ntype = 'x'\nweight = {typed}");
            let config: Config = toml::from_str(&text).unwrap();
            assert_eq!(config.connectors[0].weight(), used, "{typed}");
        }
    }
}
