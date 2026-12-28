//! Location extraction from news headlines and sources

use crate::text_match::{find_name, without_phrases};

/// Known news source headquarters locations
///
/// Maps news source names (as returned by NewsAPI) to their headquarters cities,
/// used when a story names no city.
const SOURCE_LOCATIONS: &[(&str, &str)] = &[
    // Major US News Sources
    ("Bloomberg", "New York, NY"),
    ("Reuters", "New York, NY"),
    ("Associated Press", "New York, NY"),
    ("The New York Times", "New York, NY"),
    ("New York Post", "New York, NY"),
    ("The Wall Street Journal", "New York, NY"),
    ("NBC News", "New York, NY"),
    ("ABC News", "New York, NY"),
    ("CBS News", "New York, NY"),
    ("Fox News", "New York, NY"),
    ("CNBC", "New York, NY"),
    ("CNN", "Atlanta, GA"),
    ("The Washington Post", "Washington, DC"),
    ("Politico", "Washington, DC"),
    ("NPR", "Washington, DC"),
    ("USA Today", "Washington, DC"),
    ("Los Angeles Times", "Los Angeles, CA"),
    ("The Hollywood Reporter", "Los Angeles, CA"),
    ("Variety", "Los Angeles, CA"),
    ("San Francisco Chronicle", "San Francisco, CA"),
    ("TechCrunch", "San Francisco, CA"),
    ("Wired", "San Francisco, CA"),
    ("The Verge", "New York, NY"),
    ("Ars Technica", "San Francisco, CA"),
    ("Chicago Tribune", "Chicago, IL"),
    ("Chicago Sun-Times", "Chicago, IL"),
    ("The Boston Globe", "Boston, MA"),
    ("The Miami Herald", "Miami, FL"),
    ("The Seattle Times", "Seattle, WA"),
    ("The Denver Post", "Denver, CO"),
    ("Houston Chronicle", "Houston, TX"),
    ("The Dallas Morning News", "Dallas, TX"),
    ("Detroit Free Press", "Detroit, MI"),
    ("The Philadelphia Inquirer", "Philadelphia, PA"),
    ("The Arizona Republic", "Phoenix, AZ"),
    ("Star Tribune", "Minneapolis, MN"),
    // International Sources (major cities)
    ("BBC News", "London, UK"),
    ("BBC", "London, UK"),
    ("The Guardian", "London, UK"),
    ("Financial Times", "London, UK"),
    ("The Independent", "London, UK"),
    ("Daily Mail", "London, UK"),
    ("Sky News", "London, UK"),
    ("The Times", "London, UK"),
    ("The Telegraph", "London, UK"),
    ("Al Jazeera English", "Doha, Qatar"),
    ("Al Jazeera", "Doha, Qatar"),
    ("Deutsche Welle", "Berlin, Germany"),
    ("France 24", "Paris, France"),
    ("The Globe and Mail", "Toronto, Canada"),
    ("CBC News", "Toronto, Canada"),
    ("The Sydney Morning Herald", "Sydney, Australia"),
    ("ABC News (AU)", "Sydney, Australia"),
    ("South China Morning Post", "Hong Kong"),
    ("The Japan Times", "Tokyo, Japan"),
    ("The Times of India", "Mumbai, India"),
    ("Hindustan Times", "New Delhi, India"),
];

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

/// Look up location for a known news source by name
///
/// Returns the headquarters city for known news sources.
fn get_source_location(source_name: &str) -> Option<String> {
    let source_lower = source_name.to_lowercase();

    for (source, location) in SOURCE_LOCATIONS {
        if source_lower == source.to_lowercase() {
            return Some(location.to_string());
        }
    }

    None
}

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

/// Extract the location of a news item, from the most to the least specific clue:
/// 1. City named in the headline
/// 2. City named in the description
/// 3. Source headquarters
pub fn extract_location_from_news(
    headline: &str,
    description: Option<&str>,
    source: Option<&str>,
) -> Option<String> {
    extract_location(headline)
        .or_else(|| extract_location(description?))
        .or_else(|| get_source_location(source?))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ============================================================
    // Source Location Tests
    // ============================================================

    #[test]
    fn given_known_source_when_lookup_then_returns_location() {
        assert_eq!(
            get_source_location("Bloomberg"),
            Some("New York, NY".to_string())
        );
        assert_eq!(get_source_location("CNN"), Some("Atlanta, GA".to_string()));
        assert_eq!(
            get_source_location("BBC News"),
            Some("London, UK".to_string())
        );
    }

    #[test]
    fn given_source_with_different_case_when_lookup_then_still_matches() {
        assert_eq!(
            get_source_location("BLOOMBERG"),
            Some("New York, NY".to_string())
        );
        assert_eq!(
            get_source_location("bbc news"),
            Some("London, UK".to_string())
        );
    }

    #[test]
    fn given_unknown_source_when_lookup_then_returns_none() {
        assert!(get_source_location("Random Blog").is_none());
        assert!(get_source_location("Unknown Source").is_none());
    }

    // ============================================================
    // Text Location Extraction Tests
    // ============================================================

    #[test]
    fn given_headline_with_city_when_extracted_then_returns_city_state() {
        let headline = "Breaking: Major fire reported in San Francisco downtown";
        let result = extract_location(headline);
        assert_eq!(result, Some("San Francisco, CA".to_string()));
    }

    #[test]
    fn given_headline_without_city_when_extracted_then_returns_none() {
        let headline = "Global markets rally on economic news";
        let result = extract_location(headline);
        assert!(result.is_none());
    }

    // ============================================================
    // Combined Location Extraction Tests (with source priority)
    // ============================================================

    #[test]
    fn story_city_takes_priority_over_source_headquarters() {
        let headline = "San Francisco startup raises funding";
        assert_eq!(
            extract_location_from_news(headline, None, Some("Bloomberg")).as_deref(),
            Some("San Francisco, CA")
        );
        assert_eq!(
            extract_location_from_news("Markets rally", None, Some("Bloomberg")).as_deref(),
            Some("New York, NY")
        );
    }

    #[test]
    fn given_unknown_source_and_city_in_headline_when_extracting_then_uses_headline() {
        let headline = "San Francisco startup raises funding";
        let description = None;
        let source = Some("Unknown Tech Blog");
        let result = extract_location_from_news(headline, description, source);
        assert_eq!(result, Some("San Francisco, CA".to_string()));
    }

    #[test]
    fn given_news_item_with_location_in_description_when_extracted_then_uses_description() {
        let headline = "Breaking news update";
        let description = Some("Officials in Miami report flooding");
        let result = extract_location_from_news(headline, description, None);
        assert_eq!(result, Some("Miami, FL".to_string()));
    }

    #[test]
    fn given_no_source_location_in_both_when_extracted_then_uses_headline() {
        let headline = "Seattle tech company announces layoffs";
        let description = Some("The company, based in Miami, is restructuring");
        let result = extract_location_from_news(headline, description, None);
        assert_eq!(result, Some("Seattle, WA".to_string()));
    }

    #[test]
    fn cities_match_whole_capitalised_words_in_reading_order() {
        for (text, expected) in [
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
