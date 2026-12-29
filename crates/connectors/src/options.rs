//! Reading the options of a `[[connectors]]` entry

use std::collections::BTreeMap;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::Url;
use serde::de::DeserializeOwned;

use crate::ConnectorError;

/// Read a connector's own options. `T` should deny unknown fields, so that a misspelled
/// option is reported.
pub(crate) fn read<T: DeserializeOwned>(options: toml::Table) -> Result<T, ConnectorError> {
    options
        .try_into()
        .map_err(|e: toml::de::Error| settings(without_value(e.message())))
}

/// Say what was expected but not what was found, which can be a token
fn without_value(message: &str) -> String {
    let quotes_a_value = ["invalid type", "invalid value", "unknown variant"]
        .iter()
        .any(|start| message.starts_with(start));
    match message.split_once(", expected ") {
        Some((_, expected)) if quotes_a_value => {
            format!("a value is wrong, expected {expected}")
        }
        _ => message.to_string(),
    }
}

pub(crate) fn settings(message: impl Into<String>) -> ConnectorError {
    ConnectorError::Settings(message.into())
}

/// Read a web address. The address is left out of the error, as it can hold a token.
pub(crate) fn web_address(text: &str) -> Result<Url, ConnectorError> {
    Url::parse(&expand(text)?)
        .ok()
        .filter(|url| ["http", "https"].contains(&url.scheme()))
        .ok_or_else(|| settings("`url` must start with https:// or http://"))
}

pub(crate) fn headers(headers: &BTreeMap<String, String>) -> Result<HeaderMap, ConnectorError> {
    headers
        .iter()
        .map(|(name, value)| {
            let invalid = || settings(format!("the header `{name}` is not valid"));
            let mut value = HeaderValue::from_str(&expand(value)?).map_err(|_| invalid())?;
            value.set_sensitive(true);
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
            Ok((name, value))
        })
        .collect()
}

/// Replace each `${NAME}` with that environment variable, so tokens can stay out of the
/// config file
pub(crate) fn expand(text: &str) -> Result<String, ConnectorError> {
    expand_with(text, |name| std::env::var(name).ok())
}

fn expand_with(
    text: &str,
    variable: impl Fn(&str) -> Option<String>,
) -> Result<String, ConnectorError> {
    let mut expanded = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once("${") {
        let (name, after) = after
            .split_once('}')
            .ok_or_else(|| settings("a `${` has no closing `}`"))?;
        let value = variable(name)
            .ok_or_else(|| settings(format!("the environment variable {name} is not set")))?;
        expanded.push_str(before);
        expanded.push_str(&value);
        rest = after;
    }
    expanded.push_str(rest);
    Ok(expanded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn variables_are_replaced_once() {
        let variable = |name: &str| (name == "TOKEN").then(|| "a${TOKEN}b".to_string());
        assert_eq!(
            expand_with("Bearer ${TOKEN}!", variable).unwrap(),
            "Bearer a${TOKEN}b!"
        );
        assert_eq!(expand_with("cost: $5", variable).unwrap(), "cost: $5");
        assert!(expand_with("${OTHER}", variable).is_err());
        assert!(expand_with("${TOKEN", variable).is_err());
    }
}
