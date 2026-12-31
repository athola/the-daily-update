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
#[cfg(all(test, unix))]
mod test_processes;

use api::http::HttpError;
use config::feed::ConnectorConfig;
use config::settings::ApiKeys;
use data::models::{clean_text, Story};
use futures::future::BoxFuture;
use reqwest::Client;
use thiserror::Error;

/// A source of stories
pub trait Connector: Send + Sync {
    /// Fetch the current stories, best or newest first
    fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>>;
}

/// What a connector brought back
#[derive(Debug, Default, PartialEq)]
pub struct Fetched {
    pub stories: Vec<Story>,
    /// What is wrong although there are stories. Shown in the news panel.
    pub problem: Option<String>,
    /// Details for the log
    pub notes: Vec<String>,
}

impl From<Vec<Story>> for Fetched {
    fn from(stories: Vec<Story>) -> Self {
        Self {
            stories,
            ..Self::default()
        }
    }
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

    /// The source answered with an error of its own
    #[error("{0}")]
    Refused(String),

    /// A command or server did not do its work
    #[error("{0}")]
    Failed(String),
}

impl ConnectorError {
    /// Add the last line that a program printed to its error output. It usually says more,
    /// unless the program has explained itself already.
    pub(crate) fn with_printed(self, line: Option<String>) -> Self {
        match (self, line) {
            (Self::Content(message), Some(line)) => Self::Content(format!("{message}: {line}")),
            (Self::Failed(message), Some(line)) => Self::Failed(format!("{message}: {line}")),
            (error, _) => error,
        }
    }
}

/// Text for an error message. Web addresses can hold a token, also those that a server
/// redirects to, so they are left out before the text is shortened.
pub(crate) fn short_text(text: &str) -> String {
    let mut shown = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("http") {
        let (before, from_address) = rest.split_at(start);
        shown.push_str(before);
        if !from_address.starts_with("http://") && !from_address.starts_with("https://") {
            shown.push_str("http");
            rest = &from_address["http".len()..];
            continue;
        }
        let end = from_address
            .find(|c: char| c.is_whitespace() || "\"<>".contains(c))
            .unwrap_or(from_address.len());
        let address = from_address[..end].trim_end_matches([')', ',', '.', ':', ';']);
        shown.push_str("[address]");
        rest = &from_address[address.len()..];
    }
    shown.push_str(rest);
    clean_text(&shown)
}

/// What the app tells every connector
pub(crate) struct Context<'a> {
    pub keys: &'a ApiKeys,
    /// Shared by the connectors that need no settings of their own
    pub client: &'a Client,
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
pub fn build(
    config: &ConnectorConfig,
    keys: &ApiKeys,
    client: &Client,
) -> Result<Box<dyn Connector>, String> {
    if let Some(problem) = config.problem() {
        return Err(problem);
    }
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
        client,
        limit: config.limit(),
    };
    build(config.options.clone(), &context).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::test_server::{serve_each, test_client};
    use config::settings::Config;

    /// Build the only connector of a config file
    pub(crate) fn connector(entry: &str) -> Result<Box<dyn Connector>, String> {
        let config: Config = toml::from_str(&format!("[[connectors]]\n{entry}")).unwrap();
        build(&config.connectors[0], &config.api_keys(), &test_client())
    }

    #[test]
    fn only_known_sites_have_errors_that_anyone_may_read() {
        let public = REGISTRY.iter().map(|(kind, _)| *kind);
        let public = public.filter(|kind| !ConnectorConfig::new(kind).has_private_errors());
        let expected = [config::feed::NEWSAPI, "hackernews", "lobsters", "feed"];
        assert_eq!(public.collect::<Vec<_>>(), expected);
        assert!(ConnectorConfig::new("added later").has_private_errors());
    }

    fn build_from(entry: &str) -> Result<(), String> {
        connector(entry).map(|_| ())
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_limit_in_the_config_applies() {
        let entry = r#"type = 'command'
            command = 'echo'
            args = ['[{"title": "One"}, {"title": "Two"}]']
            limit = 1"#;
        let fetched = connector(entry).unwrap().fetch().await.unwrap();
        assert_eq!(fetched.stories.len(), 1);
        assert_eq!(fetched.stories[0].headline, "One");
    }

    #[tokio::test]
    async fn private_headers_are_not_sent_to_another_server() {
        for options in ["type = 'feed'", "type = 'mcp'\ntool = 'top'"] {
            let (target, received) = serve_each(&[("200 OK", "", "[]")]);
            let location = target.replace("127.0.0.1", "localhost");
            let location = format!("Location: {location}/\r\n");
            let (url, _requests) = serve_each(&[("307 Temporary Redirect", &location, "")]);
            let entry = format!("{options}\nurl = '{url}'\nheaders = {{ X-Token = 'SECRET' }}");
            assert!(connector(&entry).unwrap().fetch().await.is_err());
            assert!(received.try_recv().is_err(), "{options}");
        }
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
                match build(connector, &config.api_keys(), &test_client()) {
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
            (
                "type = 'mcp'\ncommand = 'x'\ntool = 'x'\nheaders = { A = 'SECRET' }",
                "`headers` only works with `url`",
            ),
            (
                "type = 'mcp'\nurl = 'https://a.example'\ntool = 'x'\nargs = ['SECRET']",
                "`args` and `env` only work with `command`",
            ),
            (
                "type = 'mcp'\ncommand = 'x'\nresource = 'x'\narguments = { a = 'SECRET' }",
                "`arguments` only works with `tool`",
            ),
            (
                "type = 'lobsters'\nlist = 'newest'\ntags = ['rust']",
                "either `list` or `tags`",
            ),
        ] {
            let error = build_from(entry).unwrap_err();
            assert!(error.contains(problem), "{entry}: {error}");
            assert!(!error.contains("SECRET"), "{entry}: {error}");
        }
    }

    #[test]
    fn every_web_address_is_left_out_of_messages() {
        assert_eq!(
            short_text("for url (https://a.b/c?t=S(1)S), then \"http://d/S\". See https://e/S."),
            "for url ([address]), then \"[address]\". See [address]."
        );
        assert_eq!(short_text("https://"), "[address]");
        assert_eq!(short_text("no http here"), "no http here");
    }

    /// No deadline can interrupt it, and other sources wait meanwhile
    #[test]
    fn a_message_full_of_addresses_is_read_quickly() {
        let started = std::time::Instant::now();
        assert!(short_text(&"http://a ".repeat(100_000)).starts_with("[address] [address]"));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
