//! API key validation

use std::fmt;

/// An API key that can safely be sent in a request header
#[derive(Clone, PartialEq, Eq)]
pub struct ApiKey(String);

impl ApiKey {
    /// Accept letters, digits, hyphens and underscores, ignoring surrounding spaces.
    /// Quotes and other pasted extras are the usual reason for a refusal.
    pub fn parse(text: &str) -> Option<Self> {
        let key = text.trim();
        let valid = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        (!key.is_empty() && key.chars().all(valid)).then(|| Self(key.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for ApiKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_keys_are_trimmed() {
        let key = ApiKey::parse(" abc123-def_456 ").unwrap();
        assert_eq!(key.as_str(), "abc123-def_456");
        assert!(!format!("{key:?}").contains("abc"));
    }

    #[test]
    fn blank_and_malformed_keys_are_refused() {
        for text in ["", "   ", "\"quoted\"", "abc!@#def", "two words", "clé"] {
            assert_eq!(ApiKey::parse(text), None, "{text}");
        }
    }
}
