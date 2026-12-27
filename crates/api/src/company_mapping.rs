//! Company name to stock ticker mapping
//!
//! Provides a static mapping of well-known company names to their stock symbols.
//! Uses case-insensitive matching with word boundary detection.

/// Static mapping of company names/keywords to stock symbols
const COMPANY_TICKERS: &[(&str, &str)] = &[
    // Major tech companies
    ("apple", "AAPL"),
    ("iphone", "AAPL"),
    ("ipad", "AAPL"),
    ("mac", "AAPL"),
    ("google", "GOOGL"),
    ("alphabet", "GOOGL"),
    ("microsoft", "MSFT"),
    ("windows", "MSFT"),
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
    ("visa", "V"),
    ("mastercard", "MA"),
    ("paypal", "PYPL"),
    // Retail & Consumer
    ("walmart", "WMT"),
    ("target", "TGT"),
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
    ("zoom", "ZM"),
];

/// Extract stock symbols from a headline
///
/// Returns a list of unique symbols found in the headline.
/// Returns an empty list if no companies are detected.
pub fn extract_symbols(headline: &str) -> Vec<String> {
    let headline_lower = headline.to_lowercase();
    let mut symbols: Vec<String> = Vec::new();

    for (keyword, symbol) in COMPANY_TICKERS {
        if contains_word(&headline_lower, keyword) && !symbols.iter().any(|s| s == symbol) {
            symbols.push(symbol.to_string());
        }
    }

    symbols
}

/// Check if text contains a word (with word boundaries)
/// Iterates all occurrences to avoid missing valid matches after partial ones.
fn contains_word(text: &str, word: &str) -> bool {
    let mut start = 0;
    while let Some(rel_pos) = text[start..].find(word) {
        let byte_pos = start + rel_pos;

        // Check character before the match
        let before_ok = byte_pos == 0
            || !text[..byte_pos]
                .chars()
                .next_back()
                .unwrap_or(' ')
                .is_alphanumeric();

        // Check character after the match
        let after_byte = byte_pos + word.len();
        let after_ok = after_byte >= text.len()
            || !text[after_byte..]
                .chars()
                .next()
                .unwrap_or(' ')
                .is_alphanumeric();

        if before_ok && after_ok {
            return true;
        }

        start = byte_pos + word.len();
    }
    false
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
    fn given_partial_then_valid_occurrence_when_checked_then_matches() {
        // "inapple" contains "apple" at non-word-boundary, but standalone "apple" should match
        assert!(contains_word("inapple apple earnings", "apple"));
    }

    #[test]
    fn given_only_partial_match_when_checked_then_no_match() {
        assert!(!contains_word("snapple tastes great", "apple"));
    }
}
