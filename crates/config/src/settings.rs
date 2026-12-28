//! Application configuration

use anyhow::{anyhow, Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Main configuration structure
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub ui: UiConfig,
    /// Keys stored in the config file
    #[serde(default)]
    pub apis: ApiConfig,
    /// Keys from environment variables. These are never written to disk.
    #[serde(skip)]
    pub env_apis: ApiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GeneralConfig {
    #[serde(default = "default_location")]
    pub default_location: String,
    #[serde(default)]
    pub vim_mode: bool,
    #[serde(default = "default_watchlist")]
    pub default_watchlist: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    #[serde(default = "default_theme")]
    pub theme: String,
}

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

fn default_location() -> String {
    "New York,US".to_string()
}

/// Watchlist used when none is configured
pub fn default_watchlist() -> Vec<String> {
    vec!["SPY".to_string(), "QQQ".to_string(), "DIA".to_string()]
}

fn default_theme() -> String {
    "dark".to_string()
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            default_location: default_location(),
            vim_mode: false,
            default_watchlist: default_watchlist(),
        }
    }
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            theme: default_theme(),
        }
    }
}

impl Config {
    /// Get the config file path
    pub fn config_path() -> Result<PathBuf> {
        let proj_dirs = ProjectDirs::from("com", "dailyupdate", "daily-update")
            .context("Could not determine config directory")?;

        let config_dir = proj_dirs.config_dir();
        fs::create_dir_all(config_dir)?;

        Ok(config_dir.join("config.toml"))
    }

    /// Get the data directory path
    pub fn data_dir() -> Result<PathBuf> {
        let proj_dirs = ProjectDirs::from("com", "dailyupdate", "daily-update")
            .context("Could not determine data directory")?;

        let data_dir = proj_dirs.data_dir();
        fs::create_dir_all(data_dir)?;

        Ok(data_dir.to_path_buf())
    }

    /// Get the database path
    pub fn database_path() -> Result<PathBuf> {
        Ok(Self::data_dir()?.join("data.db"))
    }

    /// Load config from file, falling back to defaults
    pub fn load() -> Result<Self> {
        Self::load_from(&Self::config_path()?, |name| std::env::var(name).ok())
    }

    fn load_from(path: &Path, env: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let mut config: Config = if path.exists() {
            restrict_to_owner(path);
            let content = fs::read_to_string(path)
                .with_context(|| format!("Failed to read config from {:?}", path))?;
            toml::from_str(&content).map_err(|e| parse_error(path, &content, &e))?
        } else {
            Config::default()
        };

        config.env_apis = ApiConfig {
            news_api_key: env("NEWS_API_KEY"),
            weather_api_key: env("WEATHER_API_KEY"),
            tiingo_api_key: env("TIINGO_API_KEY"),
        };
        Ok(config)
    }

    /// Save config to file, without the keys that came from the environment
    pub fn save(&self) -> Result<()> {
        self.save_to(&Self::config_path()?)
    }

    fn save_to(&self, path: &Path) -> Result<()> {
        let content = toml::to_string_pretty(self)?;
        // Follow a symlinked config instead of replacing the link
        let path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        write_private(&path, &content)
            .with_context(|| format!("Failed to save config to {:?}", path))
    }

    /// API keys to use: environment variables take precedence over the file
    pub fn api_keys(&self) -> ApiConfig {
        let pick = |env: &Option<String>, file: &Option<String>| {
            [env, file]
                .into_iter()
                .flatten()
                .find(|key| !key.trim().is_empty())
                .cloned()
        };
        ApiConfig {
            news_api_key: pick(&self.env_apis.news_api_key, &self.apis.news_api_key),
            weather_api_key: pick(&self.env_apis.weather_api_key, &self.apis.weather_api_key),
            tiingo_api_key: pick(&self.env_apis.tiingo_api_key, &self.apis.tiingo_api_key),
        }
    }

    /// Check if all required API keys are present and non-blank
    pub fn has_api_keys(&self) -> bool {
        self.missing_api_keys().is_empty()
    }

    /// Get the environment variable names of missing or blank API keys
    pub fn missing_api_keys(&self) -> Vec<&'static str> {
        let keys = self.api_keys();
        [
            ("NEWS_API_KEY", keys.news_api_key),
            ("WEATHER_API_KEY", keys.weather_api_key),
            ("TIINGO_API_KEY", keys.tiingo_api_key),
        ]
        .into_iter()
        .filter(|(_, key)| key.is_none())
        .map(|(name, _)| name)
        .collect()
    }
}

/// Describe a parse error by line only: TOML errors quote the line, which may hold a key
fn parse_error(path: &Path, content: &str, error: &toml::de::Error) -> anyhow::Error {
    let line = error
        .span()
        .and_then(|span| content.get(..span.start))
        .map_or(1, |before| before.matches('\n').count() + 1);
    anyhow!("Failed to parse {:?}, line {}", path, line)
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
                let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode & 0o700));
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Atomically write a file only its owner can read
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
        assert_eq!(keys.news_api_key.as_deref(), Some("env-news"));
        assert_eq!(keys.weather_api_key.as_deref(), Some("env-weather"));
        assert_eq!(keys.tiingo_api_key.as_deref(), Some("file-tiingo"));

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

    #[test]
    fn missing_keys_shrink_as_keys_are_set() {
        let mut config = Config::default();
        assert_eq!(
            config.missing_api_keys(),
            ["NEWS_API_KEY", "WEATHER_API_KEY", "TIINGO_API_KEY"]
        );

        config.apis.news_api_key = Some("a".to_string());
        config.apis.tiingo_api_key = Some("c".to_string());
        assert_eq!(config.missing_api_keys(), ["WEATHER_API_KEY"]);
        assert!(!config.has_api_keys());

        config.apis.weather_api_key = Some("b".to_string());
        assert!(config.missing_api_keys().is_empty());
        assert!(config.has_api_keys());
    }

    #[test]
    fn blank_keys_count_as_missing() {
        let mut config = Config::default();
        config.apis.news_api_key = Some(String::new());
        config.apis.weather_api_key = Some("  ".to_string());
        assert_eq!(config.missing_api_keys().len(), 3);
    }
}
