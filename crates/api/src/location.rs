//! Finding the US city a news story names

use data::models::clean_text;

use crate::text_match::{find_name, without_phrases};

/// Known US cities for location extraction
const US_CITIES: &[(&str, &str)] = &[
    ("New York", "NY"),
    ("Los Angeles", "CA"),
    ("Chicago", "IL"),
    ("Houston", "TX"),
    ("Phoenix", "AZ"),
    ("Philadelphia", "PA"),
    ("San Antonio", "TX"),
    ("San Diego", "CA"),
    ("Dallas", "TX"),
    ("San Jose", "CA"),
    ("Austin", "TX"),
    ("Jacksonville", "FL"),
    ("San Francisco", "CA"),
    ("Seattle", "WA"),
    ("Denver", "CO"),
    ("Washington", "DC"),
    ("Boston", "MA"),
    ("Nashville", "TN"),
    ("Detroit", "MI"),
    ("Portland", "OR"),
    ("Miami", "FL"),
    ("Atlanta", "GA"),
    ("Las Vegas", "NV"),
    ("Minneapolis", "MN"),
    ("Cleveland", "OH"),
    ("Orlando", "FL"),
    ("Tampa", "FL"),
    ("Pittsburgh", "PA"),
    ("Cincinnati", "OH"),
    ("St. Louis", "MO"),
    ("Baltimore", "MD"),
    ("Kansas City", "MO"),
    ("Charlotte", "NC"),
    ("Raleigh", "NC"),
    ("Salt Lake City", "UT"),
    ("Sacramento", "CA"),
    ("Milwaukee", "WI"),
    ("Buffalo", "NY"),
    ("Richmond", "VA"),
    ("Louisville", "KY"),
    ("New Orleans", "LA"),
    ("Oklahoma City", "OK"),
    ("Hartford", "CT"),
    ("Memphis", "TN"),
    ("Honolulu", "HI"),
    ("Anchorage", "AK"),
];

/// Phrases in which a city name means something else
const NOT_CITIES: &[&str] = &["washington state", "joaquin phoenix"];

/// Extract the first US city named in a headline or description
fn extract_location(text: &str) -> Option<String> {
    let text = without_phrases(text, NOT_CITIES);

    US_CITIES
        .iter()
        .filter_map(|(city, state)| Some((find_name(&text, city)?, city, state)))
        .min_by_key(|(position, ..)| *position)
        .map(|(_, city, state)| format!("{}, {}", city, state))
}

/// Find the US city a story names, in its headline or else at the start of its description
pub fn extract_location_from_news(headline: &str, description: Option<&str>) -> Option<String> {
    extract_location(headline).or_else(|| extract_location(&clean_text(description?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_headline_comes_before_the_description() {
        for (headline, description, expected) in [
            (
                "Seattle firm cuts jobs",
                Some("Based in Miami"),
                Some("Seattle, WA"),
            ),
            (
                "Breaking news",
                Some("Flooding in Miami"),
                Some("Miami, FL"),
            ),
            ("Breaking news", Some("No details yet"), None),
            ("Breaking news", None, None),
        ] {
            let location = extract_location_from_news(headline, description);
            assert_eq!(location.as_deref(), expected, "{headline}");
        }
    }

    /// No deadline can interrupt the search
    #[test]
    fn a_huge_description_is_read_quickly() {
        let started = std::time::Instant::now();
        let description = "Washington State ".repeat(100_000);
        assert_eq!(extract_location_from_news("News", Some(&description)), None);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn cities_match_whole_capitalised_words_in_reading_order() {
        for (text, expected) in [
            (
                "Major fire in San Francisco downtown",
                Some("San Francisco, CA"),
            ),
            ("Global markets rally", None),
            ("Charlottesville marks anniversary", None),
            ("Best buffalo wings recipes", None),
            ("Washington State beats Oregon", None),
            ("SEATTLE storm warning", Some("Seattle, WA")),
            ("Miami team flies to New York", Some("Miami, FL")),
        ] {
            assert_eq!(extract_location(text).as_deref(), expected, "{text}");
        }
    }
}
