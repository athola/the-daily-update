//! Company name to stock ticker mapping
//!
//! Provides a static mapping of well-known company names to their stock symbols.
//! Symbols found here join the user's watchlist, so names that are also ordinary
//! words are listed only in a form that is clearly the company.

use crate::text_match::{find_name, without_phrases};

/// Static mapping of company names/keywords to stock symbols
const COMPANY_TICKERS: &[(&str, &str)] = &[
    // Major tech companies
    ("apple", "AAPL"),
    ("iphone", "AAPL"),
    ("ipad", "AAPL"),
    ("macbook", "AAPL"),
    ("imac", "AAPL"),
    ("google", "GOOGL"),
    ("alphabet", "GOOGL"),
    ("microsoft", "MSFT"),
    ("windows 11", "MSFT"),
    ("azure", "MSFT"),
    ("amazon", "AMZN"),
    ("aws", "AMZN"),
    ("meta", "META"),
    ("facebook", "META"),
    ("instagram", "META"),
    ("nvidia", "NVDA"),
    ("tesla", "TSLA"),
    ("netflix", "NFLX"),
    // Financial
    ("jpmorgan", "JPM"),
    ("jp morgan", "JPM"),
    ("goldman", "GS"),
    ("goldman sachs", "GS"),
    ("bank of america", "BAC"),
    ("wells fargo", "WFC"),
    ("visa inc", "V"),
    ("mastercard", "MA"),
    ("paypal", "PYPL"),
    // Retail & Consumer
    ("walmart", "WMT"),
    ("target corp", "TGT"),
    ("target stores", "TGT"),
    ("costco", "COST"),
    ("home depot", "HD"),
    ("starbucks", "SBUX"),
    ("mcdonald", "MCD"),
    ("coca-cola", "KO"),
    ("coca cola", "KO"),
    ("pepsi", "PEP"),
    ("nike", "NKE"),
    ("disney", "DIS"),
    // Healthcare
    ("pfizer", "PFE"),
    ("johnson & johnson", "JNJ"),
    ("unitedhealth", "UNH"),
    ("moderna", "MRNA"),
    // Other major companies
    ("boeing", "BA"),
    ("exxon", "XOM"),
    ("chevron", "CVX"),
    ("intel", "INTC"),
    ("amd", "AMD"),
    ("salesforce", "CRM"),
    ("oracle", "ORCL"),
    ("ibm", "IBM"),
    ("cisco", "CSCO"),
    ("uber", "UBER"),
    ("airbnb", "ABNB"),
    ("spotify", "SPOT"),
    ("zoom video", "ZM"),
    ("zoom communications", "ZM"),
];

/// Phrases in which a company name means something else
const NOT_COMPANIES: &[&str] = &[
    "amazon basin",
    "amazon rainforest",
    "amazon river",
    "apple pie",
    "big apple",
    "intel officials",
    "meta-analyses",
    "meta-analysis",
];

/// Extract the unique stock symbols of companies named in a headline
pub fn extract_symbols(headline: &str) -> Vec<String> {
    let headline = without_phrases(headline, NOT_COMPANIES);
    let mut symbols: Vec<String> = Vec::new();

    for (name, symbol) in COMPANY_TICKERS {
        if find_name(&headline, name).is_some() && !symbols.iter().any(|s| s == symbol) {
            symbols.push(symbol.to_string());
        }
    }

    symbols
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn given_headline_with_apple_when_extracted_then_returns_aapl() {
        let symbols = extract_symbols("Apple announces new iPhone 15");
        assert!(symbols.contains(&"AAPL".to_string()));
    }

    #[test]
    fn given_headline_with_multiple_companies_when_extracted_then_returns_all() {
        let symbols = extract_symbols("Apple and Google compete in AI race");
        assert!(symbols.contains(&"AAPL".to_string()));
        assert!(symbols.contains(&"GOOGL".to_string()));
    }

    #[test]
    fn given_headline_with_no_companies_when_extracted_then_returns_empty() {
        let symbols = extract_symbols("Stock market sees mixed trading");
        assert!(symbols.is_empty());
    }

    #[test]
    fn given_headline_with_product_name_when_extracted_then_returns_parent_company() {
        let symbols = extract_symbols("iPhone sales break records");
        assert!(symbols.contains(&"AAPL".to_string()));
    }

    #[test]
    fn given_headline_with_partial_match_when_extracted_then_no_false_positive() {
        // "application" contains "apple" but shouldn't match
        let symbols = extract_symbols("Mobile application downloads surge");
        assert!(symbols.is_empty());
    }

    #[test]
    fn given_case_insensitive_when_extracted_then_matches() {
        let symbols = extract_symbols("NVIDIA GPUs dominate AI market");
        assert!(symbols.contains(&"NVDA".to_string()));
    }

    #[test]
    fn given_duplicate_mentions_when_extracted_then_unique_list() {
        let symbols = extract_symbols("Apple iPhone and Apple Mac both updated");
        assert_eq!(symbols.iter().filter(|s| *s == "AAPL").count(), 1);
    }

    #[test]
    fn given_headline_with_unicode_when_extracted_then_matches() {
        let symbols = extract_symbols("café Apple reports earnings");
        assert!(symbols.contains(&"AAPL".to_string()));
    }

    #[test]
    fn ordinary_words_are_not_companies() {
        for headline in [
            "Police target suspect in robbery",
            "Police Target Suspect in Robbery",
            "Congress debates H-1B visa rules",
            "Trump Administration Tightens Visa Rules",
            "Senior intel officials brief lawmakers",
            "A meta-analysis of sleep studies",
            "New Meta-Analysis Questions Sleep Advice",
            "The best mac and cheese in town",
            "The Best Mac and Cheese in Town",
            "Storm shatters windows downtown",
            "Fires spread in the Amazon rainforest",
            "Apple pie wins the county fair",
            "Schools return to zoom classes",
        ] {
            assert!(extract_symbols(headline).is_empty(), "{headline}");
        }
    }

    #[test]
    fn qualified_names_still_match() {
        for (headline, symbol) in [
            ("Target Corp. beats estimates", "TGT"),
            ("Visa Inc. raises outlook", "V"),
            ("Intel unveils new chips", "INTC"),
            ("Meta unveils new glasses", "META"),
            ("New MacBook goes on sale", "AAPL"),
            ("Amazon expands same-day delivery", "AMZN"),
            ("McDonald's brings back a favourite", "MCD"),
        ] {
            assert_eq!(extract_symbols(headline), [symbol], "{headline}");
        }
    }
}
