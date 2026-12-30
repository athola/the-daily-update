//! Finding names in headlines

/// Find `name` in `text` as a whole word written like a name, returning its byte offset.
///
/// Letter case is ignored except that the match must contain a capital, so
/// "Apple" and "APPLE" are found but "apple" is not. `name` must be ASCII.
pub(crate) fn find_name(text: &str, name: &str) -> Option<usize> {
    text.char_indices().map(|(start, _)| start).find(|&start| {
        let end = start + name.len();
        let Some(found) = text.get(start..end) else {
            return false;
        };
        found.eq_ignore_ascii_case(name)
            && found.contains(|c: char| c.is_ascii_uppercase())
            && !text[..start].ends_with(char::is_alphanumeric)
            && !text[end..].starts_with(char::is_alphanumeric)
    })
}

/// Blank out phrases in which a name means something else
pub(crate) fn without_phrases(text: &str, phrases: &[&str]) -> String {
    let mut text = text.to_string();
    for phrase in phrases {
        let mut blanked = String::new();
        let mut rest = text.as_str();
        while let Some(start) = find_name(rest, phrase) {
            blanked.push_str(&rest[..start]);
            blanked.push('-');
            rest = &rest[start + phrase.len()..];
        }
        blanked.push_str(rest);
        text = blanked;
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_whole_capitalised_words() {
        assert_eq!(find_name("Pineapple and Apple", "apple"), Some(14));
        assert_eq!(find_name("APPLE rises", "apple"), Some(0));
        assert_eq!(find_name("café Apple's plan", "apple"), Some(6));
        for text in ["apple pie", "Applecart", "Snapple", "", "é", "App"] {
            assert_eq!(find_name(text, "apple"), None, "{text}");
        }
    }

    #[test]
    fn phrases_are_blanked() {
        assert_eq!(
            without_phrases("Big Apple beats Apple", &["big apple"]),
            "- beats Apple"
        );
        assert_eq!(
            without_phrases("Big Apple, big Apple and Big Apples", &["big apple"]),
            "-, - and Big Apples"
        );
    }
}
