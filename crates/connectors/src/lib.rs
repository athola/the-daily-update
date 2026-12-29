//! Connectors bring stories from other places into the feed.
//!
//! To add one, write a type that implements [`Connector`], a function that builds it from
//! its options, and a line in [`REGISTRY`]. Users can then name its type in a
//! `[[connectors]]` entry.

mod command;
mod feed;
mod hackernews;
mod lobsters;
mod mcp;
mod newsapi;
mod options;
mod parse;

use api::http::HttpError;
use config::feed::ConnectorConfig;
use config::settings::ApiKeys;
use data::models::Story;
use futures::future::BoxFuture;
use thiserror::Error;

/// A source of stories
pub trait Connector: Send + Sync {
    /// Fetch the current stories, best or newest first
    fn fetch(&self) -> BoxFuture<'_, Result<Vec<Story>, ConnectorError>>;
}

/// Why a connector has no stories to give. Shown in the news panel after its name.
#[derive(Debug, Error)]
pub enum ConnectorError {
    #[error(transparent)]
    Http(#[from] HttpError),

    /// The `[[connectors]]` entry cannot work as it is
    #[error("Check its settings: {0}")]
    Settings(String),

    /// The source answered with something that holds no stories
    #[error("{0}")]
    Content(String),

    /// A command or server did not do its work
    #[error("{0}")]
    Failed(String),
}

/// What the app tells every connector
pub struct Context<'a> {
    pub keys: &'a ApiKeys,
    /// Most stories to return
    pub limit: usize,
}

type Build = fn(toml::Table, &Context) -> Result<Box<dyn Connector>, ConnectorError>;

/// Every type of connector, by the name used in the config file
const REGISTRY: &[(&str, Build)] = &[
    (config::feed::NEWSAPI, newsapi::build),
    ("hackernews", hackernews::build),
    ("lobsters", lobsters::build),
    ("feed", feed::build),
    ("command", command::build),
    ("mcp", mcp::build),
];

/// Build the connector that a config entry describes
pub fn build(config: &ConnectorConfig, keys: &ApiKeys) -> Result<Box<dyn Connector>, String> {
    let Some((_, build)) = REGISTRY.iter().find(|(name, _)| *name == config.kind) else {
        let known: Vec<_> = REGISTRY.iter().map(|(name, _)| *name).collect();
        return Err(format!(
            "Unknown type \"{}\". Use one of: {}",
            config.kind,
            known.join(", ")
        ));
    };
    let context = Context {
        keys,
        limit: config.limit(),
    };
    build(config.options.clone(), &context).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::settings::Config;

    /// Build the only connector of a config file
    fn build_from(entry: &str) -> Result<(), String> {
        let config: Config = toml::from_str(&format!("[[connectors]]\n{entry}")).unwrap();
        build(&config.connectors[0], &config.api_keys()).map(|_| ())
    }

    #[test]
    fn every_type_can_be_built() {
        for entry in [
            "type = 'hackernews'",
            "type = 'hackernews'\nlist = 'show'",
            "type = 'lobsters'\ntags = ['rust']",
            "type = 'feed'\nurl = 'https://lwn.net/headlines/rss'",
            "type = 'feed'\nurl = 'http://nas.local/api'\nitems = '/data'\nfields = { title = 'name' }",
            "type = 'command'\ncommand = 'my-script'",
            "type = 'mcp'\ncommand = 'server'\ntool = 'top'\narguments = { count = 5 }",
            "type = 'mcp'\nurl = 'https://example.com/mcp'\nresource = 'feed://top'",
        ] {
            assert_eq!(build_from(entry), Ok(()), "{entry}");
        }
    }

    #[test]
    fn the_examples_in_the_readme_work() {
        let readme = include_str!("../../../README.md");
        let mut built = 0;
        for example in readme.split("```toml\n").skip(1) {
            let example = example.split("```").next().unwrap();
            let config: Config = toml::from_str(example).unwrap();
            for connector in &config.connectors {
                match build(connector, &config.api_keys()) {
                    Ok(_) => built += 1,
                    Err(e) => assert!(e.contains("TRACKER_TOKEN is not set"), "{example}: {e}"),
                }
            }
        }
        assert!(built >= 5, "only {built}");
    }

    #[test]
    fn mistakes_are_named_without_showing_values() {
        for (entry, problem) in [
            ("type = 'rss'", "Unknown type \"rss\". Use one of: newsapi"),
            ("name = 'x'", "Unknown type \"\""),
            ("type = 'newsapi'", "NEWS_API_KEY is missing or invalid"),
            ("type = 'hackernews'\nlist = 'SECRET'", "`list`"),
            ("type = 'feed'\nurl = 7", "expected a string"),
            ("type = 'feed'\nurll = 'SECRET'", "unknown field `urll`"),
            ("type = 'feed'\nurl = 'SECRET'", "`url` must start with"),
            ("type = 'feed'\nurl = 'file:///SECRET'", "`url` must start with"),
            (
                "type = 'feed'\nurl = 'https://a.example'\nheaders = { A = '${UNSET_VARIABLE_X} SECRET' }",
                "UNSET_VARIABLE_X is not set",
            ),
            (
                "type = 'feed'\nurl = 'https://a.example'\nheaders = { A = \"SECRET\\n\" }",
                "header `A`",
            ),
            ("type = 'mcp'\ntool = 'x'", "`command` or `url`"),
            ("type = 'mcp'\ncommand = 'x'", "`tool` or `resource`"),
            (
                "type = 'mcp'\ncommand = 'x'\nurl = 'https://a.example'\ntool = 'x'",
                "`command` or `url`",
            ),
        ] {
            let error = build_from(entry).unwrap_err();
            assert!(error.contains(problem), "{entry}: {error}");
            assert!(!error.contains("SECRET"), "{entry}: {error}");
        }
    }
}
