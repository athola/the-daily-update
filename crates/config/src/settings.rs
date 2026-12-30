//! Application configuration

use anyhow::{anyhow, Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use crate::feed::{ConnectorConfig, GithubConfig, InterestsConfig, RankingConfig, NEWSAPI};
use crate::ApiKey;

/// Every key the config file may contain, by section
const KNOWN_KEYS: &[(&str, &[&str])] = &[
    (
        "general",
        &["default_location", "vim_mode", "default_watchlist"],
    ),
    ("ui", &["theme"]),
    (
        "apis",
        &["news_api_key", "weather_api_key", "tiingo_api_key"],
    ),
    ("interests", &["mute", "topics"]),
    ("github", &["user", "projects"]),
    (
        "ranking",
        &["virality", "half_life_hours", "diversity", "explore"],
    ),
];

/// The environment variables that can hold an API key: news, weather and stocks
pub const API_KEY_VARIABLES: [&str; 3] = ["NEWS_API_KEY", "WEATHER_API_KEY", "TIINGO_API_KEY"];

/// A list of tables, whose entries each connector checks for itself
const CONNECTORS: &str = "connectors";

/// Main configuration structure
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub ui: UiConfig,
    /// Keys stored in the config file
    pub apis: ApiConfig,
    pub interests: InterestsConfig,
    pub ranking: RankingConfig,
    pub github: GithubConfig,
    /// Where stories come from. Empty by default, so that nothing is fetched unasked;
    /// loading a file without this section gives the starter set.
    pub connectors: Vec<ConnectorConfig>,
    /// Keys from environment variables. These are never written to disk.
    #[serde(skip)]
    pub env_apis: ApiConfig,
    /// Names in the config file that mean nothing to this version. Saving drops them,
    /// as it does comments, after copying the file to `config.toml.bak`.
    #[serde(skip)]
    pub unknown_keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub default_location: String,
    pub vim_mode: bool,
    pub default_watchlist: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub theme: String,
}

/// API keys as they were typed, which may be blank or malformed
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct ApiConfig {
    pub news_api_key: Option<String>,
    pub weather_api_key: Option<String>,
    pub tiingo_api_key: Option<String>,
}

impl fmt::Debug for ApiConfig {
    /// Shows which keys are set, not their values
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let redact = |key: &Option<String>| key.as_ref().map(|_| "<redacted>");
        f.debug_struct("ApiConfig")
            .field("news_api_key", &redact(&self.news_api_key))
            .field("weather_api_key", &redact(&self.weather_api_key))
            .field("tiingo_api_key", &redact(&self.tiingo_api_key))
            .finish()
    }
}

/// The usable API keys
#[derive(Debug, Clone)]
pub struct ApiKeys {
    pub news: Option<ApiKey>,
    pub weather: Option<ApiKey>,
    pub tiingo: Option<ApiKey>,
}

/// An enabled `[[connectors]]` entry that has no name to store its stories under
#[derive(Debug, PartialEq)]
pub struct RefusedConnector {
    /// Its place in the config file, such as "connector 3"
    pub place: String,
    pub reason: String,
}

/// Watchlist used when none is configured
pub fn default_watchlist() -> Vec<String> {
    ["SPY", "QQQ", "DIA"].map(String::from).into()
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            default_location: "New York,US".to_string(),
            vim_mode: false,
            default_watchlist: default_watchlist(),
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
        }
    }
}

fn project_dirs() -> Result<ProjectDirs> {
    ProjectDirs::from("com", "dailyupdate", "daily-update")
        .context("Could not find your home directory")
}

fn create_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("Failed to create directory {:?}", dir))
}

impl Config {
    /// Get the config file path, creating its directory
    pub fn config_path() -> Result<PathBuf> {
        let dirs = project_dirs()?;
        create_dir(dirs.config_dir())?;
        Ok(dirs.config_dir().join("config.toml"))
    }

    /// Get the database path, creating its directory
    pub fn database_path() -> Result<PathBuf> {
        let dirs = project_dirs()?;
        create_dir(dirs.data_dir())?;
        Ok(dirs.data_dir().join("data.db"))
    }

    /// Get the log file path, creating its directory
    pub fn log_path() -> Result<PathBuf> {
        Ok(Self::database_path()?.with_file_name("daily-update.log"))
    }

    /// Load the config file and the API keys in environment variables.
    /// A missing file means defaults; a malformed one is an error.
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::config_path()?, |name| std::env::var(name).ok())
    }

    fn load_from(path: &Path, env: impl Fn(&str) -> Option<String>) -> Result<Self> {
        restrict_to_owner(path);
        let content = match fs::read_to_string(path) {
            Err(e) if e.kind() == ErrorKind::NotFound && path.is_symlink() => {
                return Err(anyhow!("{path:?} is a link to a file that does not exist"));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            content => content.with_context(|| format!("Failed to read config from {path:?}"))?,
        };
        let parse_error = |e| parse_error(path, &content, &e);
        let mut config: Config = toml::from_str(&content).map_err(parse_error)?;
        let file: toml::Table = content.parse().map_err(parse_error)?;
        config.unknown_keys = unknown_keys(&file);
        if !file.contains_key(CONNECTORS) {
            config.connectors = ConnectorConfig::starter_set();
        }

        let [news_api_key, weather_api_key, tiingo_api_key] = API_KEY_VARIABLES.map(env);
        config.env_apis = ApiConfig {
            news_api_key,
            weather_api_key,
            tiingo_api_key,
        };
        Ok(config)
    }

    /// Save config to file, without the keys that came from the environment
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::config_path()?)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        let content = toml::to_string_pretty(self)?;
        let old = fs::read_to_string(path);
        if !self.unknown_keys.is_empty() || old.as_deref().is_ok_and(may_have_comments) {
            let backup = path.with_extension("toml.bak");
            old.map_err(Into::into)
                .and_then(|old| write_private(&backup, &old))
                .with_context(|| format!("Failed to back up config to {:?}", backup))?;
        }
        // Follow a symlinked config instead of replacing the link
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        write_private(&path, &content)
            .with_context(|| format!("Failed to save config to {:?}", path))
    }

    /// API keys to use: environment variables take precedence over the file, and
    /// malformed keys are passed over
    pub fn api_keys(&self) -> ApiKeys {
        let pick = |env: &Option<String>, file: &Option<String>| {
            [env, file]
                .into_iter()
                .flatten()
                .find_map(|key| ApiKey::parse(key))
        };
        ApiKeys {
            news: pick(&self.env_apis.news_api_key, &self.apis.news_api_key),
            weather: pick(&self.env_apis.weather_api_key, &self.apis.weather_api_key),
            tiingo: pick(&self.env_apis.tiingo_api_key, &self.apis.tiingo_api_key),
        }
    }

    /// Get the environment variable names of missing, blank or malformed API keys.
    /// The news key is needed only while a NewsAPI connector is enabled.
    pub fn missing_api_keys(&self) -> Vec<&'static str> {
        let keys = self.api_keys();
        let mut connectors = self.active_connectors().into_iter().flatten();
        let uses_newsapi = connectors.any(|c| c.kind == NEWSAPI);
        let missing = [
            uses_newsapi && keys.news.is_none(),
            keys.weather.is_none(),
            keys.tiingo.is_none(),
        ];
        API_KEY_VARIABLES
            .into_iter()
            .zip(missing)
            .filter(|(_, missing)| *missing)
            .map(|(name, _)| name)
            .collect()
    }

    /// Get the environment variables that hold something other than an API key
    pub fn malformed_env_keys(&self) -> Vec<&'static str> {
        let env = &self.env_apis;
        let keys = [&env.news_api_key, &env.weather_api_key, &env.tiingo_api_key];
        let is_malformed = |key: &str| !key.trim().is_empty() && ApiKey::parse(key).is_none();
        API_KEY_VARIABLES
            .into_iter()
            .zip(keys)
            .filter(|(_, key)| key.as_deref().is_some_and(is_malformed))
            .map(|(name, _)| name)
            .collect()
    }

    /// The enabled connectors. Stories are stored and shown under their connector's name,
    /// so one without a name of its own is refused.
    pub fn active_connectors(&self) -> Vec<Result<&ConnectorConfig, RefusedConnector>> {
        let mut taken: Vec<&str> = Vec::new();
        let entries = self.connectors.iter().zip(1..);
        entries
            .filter(|(entry, _)| entry.enabled)
            .map(|(entry, position)| {
                let name = entry.name();
                let reason = match entry.problem() {
                    Some(problem) if !entry.has_usable_name() => problem,
                    _ if taken.contains(&name) => {
                        format!("Give it a `name` of its own: \"{name}\" is taken")
                    }
                    _ => {
                        taken.push(name);
                        return Ok(entry);
                    }
                };
                let place = format!("connector {position}");
                Err(RefusedConnector { place, reason })
            })
            .collect()
    }
}

/// List names the config does not use. Only names: a misplaced value may be a key.
fn unknown_keys(file: &toml::Table) -> Vec<String> {
    let mut unknown = Vec::new();
    for (section, value) in file {
        let known = KNOWN_KEYS.iter().find(|(name, _)| name == section);
        match (known, value) {
            (Some((_, keys)), toml::Value::Table(entries)) => unknown.extend(
                entries
                    .keys()
                    .filter(|key| !keys.contains(&key.as_str()))
                    .map(|key| format!("{section}.{key}")),
            ),
            _ if section == CONNECTORS => {}
            _ => unknown.push(section.clone()),
        }
    }
    unknown
}

/// Whether a config file may have notes that saving would lose. One that this program wrote
/// has none, even if a value contains the sign for them.
fn may_have_comments(content: &str) -> bool {
    let written = toml::from_str::<Config>(content)
        .ok()
        .and_then(|config| toml::to_string_pretty(&config).ok());
    content.contains('#') && written.as_deref() != Some(content)
}

/// Describe a parse error by line only: TOML errors quote the line, which may hold a key
fn parse_error(path: &Path, content: &str, error: &toml::de::Error) -> anyhow::Error {
    let line = error
        .span()
        .and_then(|span| content.get(..span.start))
        .map_or(1, |before| before.matches('\n').count() + 1);
    let hint = if error.message().contains("duplicate key") {
        ". It is already set in this file, so change it there"
    } else {
        ""
    };
    anyhow!("Failed to parse {:?}, line {}{}", path, line, hint)
}

/// Tighten a config file written by hand or by an earlier version, as it may hold keys.
/// Best effort: a file the user cannot change, such as a managed one, still loads.
fn restrict_to_owner(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        if let Ok(metadata) = fs::metadata(path) {
            let mode = metadata.permissions().mode();
            if mode & 0o077 != 0 {
                let private = fs::Permissions::from_mode(mode & 0o700);
                if let Err(e) = fs::set_permissions(path, private) {
                    log::warn!("The config file can be read by other users: {e}");
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Atomically write a file, readable only by its owner on Unix
fn write_private(path: &Path, content: &str) -> Result<()> {
    let temp = path.with_extension("toml.tmp");
    // A leftover file could have wider permissions
    let _ = fs::remove_file(&temp);

    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);

    let mut file = options.open(&temp)?;
    file.write_all(content.as_bytes())?;
    file.sync_all()?;
    fs::rename(&temp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory for a test config, never the user's own, removed afterwards
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let name = format!("daily-update-{}-{name}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn config(&self) -> PathBuf {
            self.0.join("config.toml")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn environment_keys_are_used_but_never_saved() {
        let dir = TempDir::new("env");
        let path = dir.config();
        fs::write(
            &path,
            "[apis]\nnews_api_key = \"file-news\"\ntiingo_api_key = \"file-tiingo\"",
        )
        .unwrap();
        let config = Config::load_from(&path, |name| match name {
            "NEWS_API_KEY" => Some("env-news".to_string()),
            "WEATHER_API_KEY" => Some("env-weather".to_string()),
            _ => Some(" ".to_string()),
        })
        .unwrap();

        let keys = config.api_keys();
        assert_eq!(keys.news, ApiKey::parse("env-news"));
        assert_eq!(keys.weather, ApiKey::parse("env-weather"));
        assert_eq!(keys.tiingo, ApiKey::parse("file-tiingo"));

        config.save_to(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("env-"), "{saved}");
        assert!(saved.contains("file-news") && saved.contains("file-tiingo"));
    }

    #[cfg(unix)]
    #[test]
    fn saving_makes_the_file_private_and_keeps_symlinks() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let dir = TempDir::new("private");
        let link = dir.config();
        let target = link.with_file_name("dotfiles.toml");
        fs::write(&target, "").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        symlink(&target, &link).unwrap();

        Config::default().save_to(&link).unwrap();

        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        let mode = fs::metadata(&target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(fs::read_to_string(&target).unwrap().contains("[general]"));
    }

    #[cfg(unix)]
    #[test]
    fn loading_makes_an_existing_file_private() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDir::new("tighten");
        let path = dir.config();
        fs::write(&path, "").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();

        Config::load_from(&path, |_| None).unwrap();

        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn keys_do_not_appear_in_errors_or_debug_output() {
        let dir = TempDir::new("secret");
        let path = dir.config();
        fs::write(&path, "[apis]\nnews_api_key = \"SECRET").unwrap();
        let error = Config::load_from(&path, |_| None).unwrap_err();
        let message = format!("{error:?}");
        assert!(message.contains("line 2"), "{message}");
        assert!(!message.contains("SECRET"), "{message}");

        let mut config = Config::default();
        config.apis.news_api_key = Some("SECRET".to_string());
        config.env_apis.tiingo_api_key = Some("SECRET".to_string());
        assert!(!format!("{config:?}").contains("SECRET"));
    }

    #[test]
    fn empty_toml_uses_all_defaults() {
        let config: Config = toml::from_str("").unwrap();

        assert_eq!(config.general.default_location, "New York,US");
        assert_eq!(config.general.default_watchlist, ["SPY", "QQQ", "DIA"]);
        assert!(!config.general.vim_mode);
        assert_eq!(config.ui.theme, "dark");
        assert!(config.apis.news_api_key.is_none());
        assert!(config.apis.weather_api_key.is_none());
        assert!(config.apis.tiingo_api_key.is_none());
    }

    #[test]
    fn partial_section_keeps_defaults_for_missing_fields() {
        let config: Config = toml::from_str("[general]\nvim_mode = true").unwrap();

        assert!(config.general.vim_mode);
        assert_eq!(config.general.default_location, "New York,US");
    }

    #[test]
    fn config_round_trips_through_toml() {
        let mut original = Config::default();
        original.general.default_location = "Boston, MA".to_string();
        original.general.default_watchlist = vec!["AAPL".to_string()];
        original.general.vim_mode = true;
        original.ui.theme = "solarized".to_string();
        original.apis.news_api_key = Some("news".to_string());

        let restored: Config = toml::from_str(&toml::to_string(&original).unwrap()).unwrap();

        assert_eq!(restored.general.default_location, "Boston, MA");
        assert_eq!(restored.general.default_watchlist, ["AAPL"]);
        assert!(restored.general.vim_mode);
        assert_eq!(restored.ui.theme, "solarized");
        assert_eq!(restored.apis.news_api_key.as_deref(), Some("news"));
        assert!(restored.apis.weather_api_key.is_none());
    }

    fn with_newsapi() -> Config {
        Config {
            connectors: vec![ConnectorConfig::new(NEWSAPI)],
            ..Config::default()
        }
    }

    #[test]
    fn the_news_key_is_needed_only_by_an_enabled_newsapi_connector() {
        let mut config = with_newsapi();
        config.connectors[0].enabled = false;
        config.connectors.push(ConnectorConfig::new("hackernews"));
        assert_eq!(
            config.missing_api_keys(),
            ["WEATHER_API_KEY", "TIINGO_API_KEY"]
        );
    }

    #[test]
    fn connectors_start_with_a_set_that_an_empty_list_turns_off() {
        let dir = TempDir::new("connectors");
        let path = dir.config();
        let kinds = |config: &Config| -> Vec<String> {
            config.connectors.iter().map(|c| c.kind.clone()).collect()
        };
        let starter = ["newsapi", "hackernews", "lobsters"];

        // No file yet, a file from an earlier version, and one saved by the wizard
        let config = Config::load_from(&path, |_| None).unwrap();
        assert_eq!(kinds(&config), starter);
        fs::write(&path, "[general]").unwrap();
        let config = Config::load_from(&path, |_| None).unwrap();
        assert_eq!(kinds(&config), starter);
        config.save_to(&path).unwrap();
        let config = Config::load_from(&path, |_| None).unwrap();
        assert_eq!(kinds(&config), starter);
        assert!(config.unknown_keys.is_empty(), "{config:?}");

        fs::write(&path, "connectors = []").unwrap();
        let config = Config::load_from(&path, |_| None).unwrap();
        assert!(config.connectors.is_empty() && config.unknown_keys.is_empty());
    }

    #[test]
    fn missing_keys_shrink_as_keys_are_set() {
        let mut config = with_newsapi();
        assert_eq!(
            config.missing_api_keys(),
            ["NEWS_API_KEY", "WEATHER_API_KEY", "TIINGO_API_KEY"]
        );

        config.apis.news_api_key = Some("a".to_string());
        config.apis.tiingo_api_key = Some("c".to_string());
        assert_eq!(config.missing_api_keys(), ["WEATHER_API_KEY"]);

        config.apis.weather_api_key = Some("b".to_string());
        assert!(config.missing_api_keys().is_empty());
    }

    #[test]
    fn blank_and_malformed_keys_count_as_missing() {
        let mut config = with_newsapi();
        config.apis.news_api_key = Some(String::new());
        config.apis.weather_api_key = Some("  ".to_string());
        config.apis.tiingo_api_key = Some("\"quoted\"".to_string());
        assert_eq!(config.missing_api_keys().len(), 3);

        // A malformed environment key does not hide a good one in the file
        config.apis.tiingo_api_key = Some("good".to_string());
        config.env_apis.tiingo_api_key = Some("\"quoted\"".to_string());
        assert_eq!(config.api_keys().tiingo, ApiKey::parse("good"));
        config.env_apis.weather_api_key = Some(" ".to_string());
        assert_eq!(config.malformed_env_keys(), ["TIINGO_API_KEY"]);
    }

    #[test]
    fn unknown_keys_are_named_without_their_values() {
        let dir = TempDir::new("unknown");
        let path = dir.config();
        fs::write(
            &path,
            "news_api_key = \"SECRET\"\nui = {}\n[general]\nvim = true\nvim_mode = true",
        )
        .unwrap();
        let config = Config::load_from(&path, |_| None).unwrap();
        assert!(config.general.vim_mode);
        assert_eq!(config.unknown_keys, ["general.vim", "news_api_key"]);

        // Saving drops them, so the file as it was is kept
        config.save_to(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("SECRET"));
        let backup = dir.0.join("config.toml.bak");
        assert!(fs::read_to_string(&backup).unwrap().contains("SECRET"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&backup).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // A later save has nothing to keep, and must not replace the backup
        let config = Config::load_from(&path, |_| None).unwrap();
        config.save_to(&path).unwrap();
        assert!(fs::read_to_string(&backup).unwrap().contains("SECRET"));
    }

    #[test]
    fn a_file_with_comments_is_kept_when_saving_loses_them() {
        for (content, kept) in [
            ("# mine\n[general]\n", true),
            ("[general] # mine\n", true),
            ("[general]\t# mine\n", true),
            ("[general]\nvim_mode = true# mine\n", true),
            ("[general]\ndefault_location = 'Rome'\n", false),
        ] {
            let dir = TempDir::new("comments");
            let path = dir.config();
            fs::write(&path, content).unwrap();
            let config = Config::load_from(&path, |_| None).unwrap();
            config.save_to(&path).unwrap();
            let backup = fs::read_to_string(dir.0.join("config.toml.bak")).ok();
            assert_eq!(backup.as_deref(), kept.then_some(content));
        }
    }

    #[test]
    fn a_number_sign_in_a_value_does_not_replace_an_earlier_backup() {
        let dir = TempDir::new("sign");
        let path = dir.config();
        fs::write(&path, "[general] # mine\ndefault_location = 'A#1'\n").unwrap();
        for vim_mode in [true, false] {
            let mut config = Config::load_from(&path, |_| None).unwrap();
            config.general.vim_mode = vim_mode;
            config.save_to(&path).unwrap();
        }
        let backup = fs::read_to_string(dir.0.join("config.toml.bak")).unwrap();
        assert!(backup.contains("# mine"), "{backup}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_missing_file_is_not_a_first_run() {
        let dir = TempDir::new("dangling");
        let path = dir.config();
        std::os::unix::fs::symlink(dir.0.join("gone.toml"), &path).unwrap();
        let error = Config::load_from(&path, |_| None).unwrap_err().to_string();
        assert!(
            error.contains("link to a file that does not exist"),
            "{error}"
        );
    }

    #[test]
    fn only_enabled_connectors_with_their_own_name_are_active() {
        let config: Config = toml::from_str(
            "[[connectors]]\ntype = 'hackernews'\n\
             [[connectors]]\ntype = 'lobsters'\nenabled = false\n\
             [[connectors]]\ntype = 'hackernews'\nweight = 9\n\
             [[connectors]]\ntype = 'hackernews'\nname = ''\n\
             [[connectors]]\ntype = 'hackernews'\nname = 'Show HN'\nlimit = 'x'",
        )
        .unwrap();
        let active = config.active_connectors();
        let active: Vec<_> = active
            .iter()
            .map(|entry| match entry {
                Ok(entry) => (entry.name(), None),
                Err(refused) => (refused.place.as_str(), Some(refused.reason.as_str())),
            })
            .collect();
        let taken = "Give it a `name` of its own: \"hackernews\" is taken";
        assert_eq!(
            active,
            [
                ("hackernews", None),
                ("connector 3", Some(taken)),
                ("connector 4", Some("`name` must be text")),
                // Its saved stories can still be shown under its name
                ("Show HN", None),
            ]
        );
    }

    #[test]
    fn a_section_that_is_there_twice_is_explained() {
        let dir = TempDir::new("twice");
        let path = dir.config();
        fs::write(&path, "[ranking]\n[ui]\n[ranking]\nvirality = 1\n").unwrap();
        let error = Config::load_from(&path, |_| None).unwrap_err().to_string();
        assert!(error.contains("line 3. It is already set"), "{error}");
    }

    #[test]
    fn every_saved_key_is_known() {
        let mut config = Config::default();
        for key in [
            &mut config.apis.news_api_key,
            &mut config.apis.weather_api_key,
            &mut config.apis.tiingo_api_key,
            &mut config.github.user,
        ] {
            *key = Some("key".to_string());
        }
        let saved: toml::Table = toml::to_string(&config).unwrap().parse().unwrap();
        assert!(unknown_keys(&saved).is_empty());
        for (section, keys) in KNOWN_KEYS {
            assert_eq!(saved[*section].as_table().unwrap().len(), keys.len());
        }
    }

    #[test]
    fn a_leftover_temporary_file_does_not_stop_a_save() {
        let dir = TempDir::new("leftover");
        let path = dir.config();
        fs::write(path.with_extension("toml.tmp"), "partial").unwrap();
        Config::default().save_to(&path).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains("[general]"));
    }

    #[test]
    fn directory_errors_name_the_path() {
        let dir = TempDir::new("blocked");
        let file = dir.0.join("file");
        fs::write(&file, "").unwrap();
        let error = create_dir(&file.join("sub")).unwrap_err();
        assert!(error.to_string().contains("sub"), "{error}");
    }
}
