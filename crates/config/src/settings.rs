//! Application configuration

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

/// Main configuration structure
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub general: GeneralConfig,
    #[serde(default)]
    pub ui: UiConfig,
    #[serde(default)]
    pub apis: ApiConfig,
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApiConfig {
    pub news_api_key: Option<String>,
    pub weather_api_key: Option<String>,
    pub tiingo_api_key: Option<String>,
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
        let path = Self::config_path()?;

        let mut config: Config = if path.exists() {
            let content = fs::read_to_string(&path)
                .with_context(|| format!("Failed to read config from {:?}", path))?;
            toml::from_str(&content).context("Failed to parse config file")?
        } else {
            Config::default()
        };

        // Environment variables take precedence over the file
        config.load_env_vars();
        Ok(config)
    }

    /// Load API keys from environment variables
    fn load_env_vars(&mut self) {
        if let Ok(key) = std::env::var("NEWS_API_KEY") {
            self.apis.news_api_key = Some(key);
        }
        if let Ok(key) = std::env::var("WEATHER_API_KEY") {
            self.apis.weather_api_key = Some(key);
        }
        if let Ok(key) = std::env::var("TIINGO_API_KEY") {
            self.apis.tiingo_api_key = Some(key);
        }
    }

    /// Save config to file
    pub fn save(&self) -> Result<()> {
        let path = Self::config_path()?;
        let content = toml::to_string_pretty(self)?;
        fs::write(&path, content)?;
        Ok(())
    }

    /// Check if all required API keys are present and non-blank
    pub fn has_api_keys(&self) -> bool {
        self.missing_api_keys().is_empty()
    }

    /// Get the environment variable names of missing or blank API keys
    pub fn missing_api_keys(&self) -> Vec<&'static str> {
        [
            ("NEWS_API_KEY", &self.apis.news_api_key),
            ("WEATHER_API_KEY", &self.apis.weather_api_key),
            ("TIINGO_API_KEY", &self.apis.tiingo_api_key),
        ]
        .into_iter()
        .filter(|(_, key)| key.as_deref().is_none_or(|k| k.trim().is_empty()))
        .map(|(name, _)| name)
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
