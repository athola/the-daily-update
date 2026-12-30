//! Tiingo API client for stock data

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use config::ApiKey;
use data::models::{clean_text, StockData};
use jiff::Timestamp;
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;

use crate::http::{fetch_json, http_client, HttpError};

const TIINGO_IEX_BASE: &str = "https://api.tiingo.com/iex";
const TIINGO_META_BASE: &str = "https://api.tiingo.com/tiingo/daily";

/// Prices are ready before names are looked up, so names get little time
const NAME_TIMEOUT: Duration = Duration::from_secs(5);

/// Popular stocks offered in the stock browser
pub const POPULAR_STOCKS: &[(&str, &str)] = &[
    ("SPY", "S&P 500 ETF"),
    ("QQQ", "NASDAQ ETF"),
    ("DIA", "Dow Jones ETF"),
    ("AAPL", "Apple Inc."),
    ("GOOGL", "Alphabet Inc."),
    ("MSFT", "Microsoft Corp."),
    ("AMZN", "Amazon.com"),
    ("TSLA", "Tesla Inc."),
    ("META", "Meta Platforms"),
    ("NVDA", "NVIDIA Corp."),
];

/// Tiingo IEX response
#[derive(Debug, Deserialize)]
struct TiingoResponse {
    ticker: String,
    #[serde(rename = "tngoLast")]
    last_price: Option<f64>,
    #[serde(rename = "prevClose")]
    prev_close: Option<f64>,
}

/// Tiingo daily meta response (for company name)
#[derive(Debug, Deserialize)]
struct TiingoMetaResponse {
    name: Option<String>,
}

/// Tiingo API client
pub struct StocksClient {
    api_key: ApiKey,
    client: Client,
    quotes_url: String,
    names_url: String,
    name_cache: Mutex<HashMap<String, String>>,
}

impl StocksClient {
    /// Create a new Tiingo client
    pub fn new(api_key: ApiKey) -> Result<Self, HttpError> {
        Ok(Self {
            api_key,
            client: http_client()?,
            quotes_url: TIINGO_IEX_BASE.to_string(),
            names_url: TIINGO_META_BASE.to_string(),
            name_cache: Mutex::new(HashMap::new()),
        })
    }

    /// Use names saved by an earlier session instead of looking them up again
    pub fn remember_names(&self, stocks: &[StockData]) {
        let mut names = self.names();
        for stock in stocks {
            if let Some(name) = stock.company_name() {
                names.insert(stock.symbol.clone(), name.to_string());
            }
        }
    }

    /// The name found for a symbol so far, or the symbol itself if its lookup failed
    pub fn known_name(&self, symbol: &str) -> Option<String> {
        self.names().get(symbol).cloned()
    }

    fn names(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.name_cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn request(&self, url: String) -> RequestBuilder {
        self.client
            .get(url)
            .header("Authorization", format!("Token {}", self.api_key.as_str()))
    }

    fn quotes_request(&self, symbols: &[String]) -> RequestBuilder {
        self.request(self.quotes_url.clone())
            .query(&[("tickers", symbols.join(","))])
    }

    fn name_request(&self, symbol: &str) -> RequestBuilder {
        self.request(format!("{}/{}", self.names_url, symbol.to_lowercase()))
            .timeout(NAME_TIMEOUT)
    }

    /// Resolve the company name for a symbol: cache, then API, then the symbol itself.
    /// A failed lookup is cached too, so it is not repeated on every refresh.
    async fn resolve_name(&self, symbol: &str) -> String {
        if let Some(name) = self.known_name(symbol) {
            return name;
        }

        let meta: Result<TiingoMetaResponse, _> = fetch_json(self.name_request(symbol)).await;
        if let Err(e) = &meta {
            log::warn!("Company name of {symbol}: {e}");
        }
        let name = name_or_symbol(meta.ok(), symbol);
        self.names().insert(symbol.to_string(), name.clone());
        name
    }
}

impl crate::StocksProvider for StocksClient {
    async fn fetch_stocks(&self, symbols: &[String]) -> Result<Vec<StockData>, HttpError> {
        if symbols.is_empty() {
            return Ok(Vec::new());
        }

        let quotes: Vec<TiingoResponse> = fetch_json(self.quotes_request(symbols)).await?;
        let mut stocks: Vec<StockData> = quotes.into_iter().map(to_stock_data).collect();

        // Look names up together: one request per symbol in turn would be slow
        let names =
            futures::future::join_all(stocks.iter().map(|s| self.resolve_name(&s.symbol))).await;
        for (stock, name) in stocks.iter_mut().zip(names) {
            stock.name = Some(name);
        }
        Ok(stocks)
    }
}

fn to_stock_data(quote: TiingoResponse) -> StockData {
    let change_percent = match (quote.last_price, quote.prev_close) {
        (Some(last), Some(prev)) if prev > 0.0 => Some(((last - prev) / prev) * 100.0),
        _ => None,
    };
    StockData {
        symbol: clean_text(&quote.ticker.to_uppercase()),
        name: None,
        price: quote.last_price,
        change_percent,
        fetched_at: Timestamp::now(),
    }
}

fn name_or_symbol(meta: Option<TiingoMetaResponse>, symbol: &str) -> String {
    meta.and_then(|meta| meta.name)
        .map(|name| clean_text(&name))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| symbol.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{serve, serve_each, test_client};
    use crate::StocksProvider;
    use data::test_helpers::create_test_stock_data;

    fn client() -> StocksClient {
        StocksClient::new(ApiKey::parse("KEY").unwrap()).unwrap()
    }

    #[test]
    fn requests_use_the_expected_urls_and_header() {
        let client = client();
        let symbols = ["SPY", "BRK-B"].map(String::from);
        for (request, url) in [
            (
                client.quotes_request(&symbols),
                "https://api.tiingo.com/iex?tickers=SPY%2CBRK-B",
            ),
            (
                client.name_request("SPY"),
                "https://api.tiingo.com/tiingo/daily/spy",
            ),
        ] {
            let request = request.build().unwrap();
            assert_eq!(request.url().as_str(), url);
            assert_eq!(request.headers()["Authorization"], "Token KEY");
        }
    }

    #[tokio::test]
    async fn quotes_get_names_and_a_failed_lookup_is_not_repeated() {
        let quotes = r#"[{"ticker": "SPY", "tngoLast": 1.0}]"#;
        for (status, body, name) in [
            ("200 OK", r#"{"name": "SPDR"}"#, "SPDR"),
            ("404 Not Found", "", "SPY"),
        ] {
            let (names_url, lookups) = serve_each(&[(status, "", body), (status, "", body)]);
            let client = StocksClient {
                client: test_client(),
                quotes_url: serve_each(&[("200 OK", "", quotes), ("200 OK", "", quotes)]).0,
                names_url,
                ..client()
            };
            for _ in 0..2 {
                let stocks = client.fetch_stocks(&["SPY".to_string()]).await.unwrap();
                assert_eq!(stocks[0].name.as_deref(), Some(name));
            }
            assert_eq!(lookups.try_iter().count(), 1);
        }
    }

    #[tokio::test]
    async fn no_symbols_need_no_request() {
        let client = StocksClient {
            client: test_client(),
            quotes_url: serve("500 Internal Server Error", "", ""),
            ..client()
        };
        assert!(client.fetch_stocks(&[]).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn remembered_names_need_no_request() {
        let client = client();
        client.remember_names(&[
            create_test_stock_data("AAPL"),
            StockData {
                name: Some("QQQ".to_string()),
                ..create_test_stock_data("QQQ")
            },
        ]);
        assert_eq!(client.resolve_name("AAPL").await, "AAPL Inc.");
        // A fallback to the symbol is not a real name, so it is looked up again
        assert_eq!(client.known_name("QQQ"), None);
    }

    #[test]
    fn missing_names_fall_back_to_the_symbol() {
        let meta = |name: Option<&str>| {
            Some(TiingoMetaResponse {
                name: name.map(str::to_string),
            })
        };
        assert_eq!(name_or_symbol(meta(Some("Apple Inc")), "AAPL"), "Apple Inc");
        for missing in [None, meta(None), meta(Some("")), meta(Some("  "))] {
            assert_eq!(name_or_symbol(missing, "AAPL"), "AAPL");
        }
    }

    #[test]
    fn quotes_are_converted() {
        let change = |json: &str| {
            let stock = to_stock_data(serde_json::from_str(json).unwrap());
            assert_eq!(stock.symbol, "SPY");
            stock.change_percent
        };
        assert_eq!(
            change(r#"{"ticker": "spy", "tngoLast": 110.0, "prevClose": 100.0}"#),
            Some(10.0)
        );
        for json in [
            r#"{"ticker": "SPY", "tngoLast": 110.0, "prevClose": 0.0}"#,
            r#"{"ticker": "SPY", "tngoLast": null, "prevClose": 100.0}"#,
            r#"{"ticker": "SPY"}"#,
        ] {
            assert_eq!(change(json), None);
        }
    }
}
