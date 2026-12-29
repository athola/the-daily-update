//! Company name to stock ticker mapping
//!
//! Provides a static mapping of well-known company names to their stock symbols.
//! Symbols found here join the user's watchlist, so false matches matter. A name must
//! be written with a capital letter, names that are also ordinary words ("target",
//! "visa") are listed only in a form that is clearly the company, and `NOT_COMPANIES`
//! lists phrases in which the rest mean something else.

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
    fn each_company_named_is_listed_once() {
        let symbols = extract_symbols("Apple iPhone and Apple Mac compete with Google");
        assert_eq!(symbols, ["AAPL", "GOOGL"]);
    }

    #[test]
    fn ordinary_words_are_not_companies() {
        for headline in [
            "Stock market sees mixed trading",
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
            "PineApple growers report a record harvest",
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
            ("iPhone sales break records", "AAPL"),
            ("Amazon expands same-day delivery", "AMZN"),
            ("McDonald's brings back a favourite", "MCD"),
        ] {
            assert_eq!(extract_symbols(headline), [symbol], "{headline}");
        }
    }
}
