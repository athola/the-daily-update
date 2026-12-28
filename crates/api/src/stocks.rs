//! Tiingo API client for stock data

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::Utc;
use data::models::{clean_text, StockData};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use thiserror::Error;

use crate::http::{fetch_json, http_client, HttpError};
use crate::ApiKey;

const TIINGO_IEX_BASE: &str = "https://api.tiingo.com/iex";
const TIINGO_META_BASE: &str = "https://api.tiingo.com/tiingo/daily";

/// Prices are ready before names are looked up, so names get little time
const NAME_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Error)]
pub enum StocksApiError {
    #[error(transparent)]
    Http(#[from] HttpError),
}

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
    name_cache: Mutex<HashMap<String, String>>,
}

impl StocksClient {
    /// Create a new Tiingo client
    pub fn new(api_key: ApiKey) -> Result<Self, HttpError> {
        Ok(Self {
            api_key,
            client: http_client()?,
            name_cache: Mutex::new(HashMap::new()),
        })
    }

    /// Use names saved by an earlier session instead of looking them up again
    pub fn remember_names(&self, stocks: &[StockData]) {
        let mut names = self.names();
        for stock in stocks {
            if let Some(name) = stock.name.as_ref().filter(|name| **name != stock.symbol) {
                names.insert(stock.symbol.clone(), name.clone());
            }
        }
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

    /// Resolve the company name for a symbol: cache, then API, then the symbol itself.
    /// A failed lookup is cached too, so it is not repeated on every refresh.
    async fn resolve_name(&self, symbol: &str) -> String {
        if let Some(name) = self.names().get(symbol) {
            return name.clone();
        }

        let url = format!("{}/{}", TIINGO_META_BASE, symbol.to_lowercase());
        let meta: Result<TiingoMetaResponse, _> =
            fetch_json(self.request(url).timeout(NAME_TIMEOUT)).await;
        let name = name_or_symbol(meta.ok(), symbol);
        self.names().insert(symbol.to_string(), name.clone());
        name
    }

    /// Get available stocks for the browser
    pub fn available_stocks() -> Vec<(String, String)> {
        vec![
            ("SPY".to_string(), "S&P 500 ETF".to_string()),
            ("QQQ".to_string(), "NASDAQ ETF".to_string()),
            ("DIA".to_string(), "Dow Jones ETF".to_string()),
            ("AAPL".to_string(), "Apple Inc.".to_string()),
            ("GOOGL".to_string(), "Alphabet Inc.".to_string()),
            ("MSFT".to_string(), "Microsoft Corp.".to_string()),
            ("AMZN".to_string(), "Amazon.com".to_string()),
            ("TSLA".to_string(), "Tesla Inc.".to_string()),
            ("META".to_string(), "Meta Platforms".to_string()),
            ("NVDA".to_string(), "NVIDIA Corp.".to_string()),
        ]
    }
}

impl std::str::FromStr for StocksClient {
    type Err = Box<dyn std::error::Error + Send + Sync>;

    fn from_str(api_key: &str) -> Result<Self, Self::Err> {
        let key: ApiKey = api_key.parse()?;
        Ok(Self::new(key)?)
    }
}

impl crate::StocksProvider for StocksClient {
    async fn fetch_stocks(&self, symbols: &[String]) -> Result<Vec<StockData>, StocksApiError> {
        if symbols.is_empty() {
            return Ok(Vec::new());
        }

        let request = self
            .request(TIINGO_IEX_BASE.to_string())
            .query(&[("tickers", symbols.join(","))]);
        let mut stocks: Vec<StockData> = fetch_json::<Vec<TiingoResponse>>(request)
            .await?
            .into_iter()
            .map(to_stock_data)
            .collect();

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
        fetched_at: Utc::now(),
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
    use data::test_helpers::create_test_stock_data;

    #[tokio::test]
    async fn remembered_names_need_no_request() {
        let client: StocksClient = "test_key".parse().unwrap();
        client.remember_names(&[
            create_test_stock_data("AAPL"),
            StockData {
                name: Some("QQQ".to_string()),
                ..create_test_stock_data("QQQ")
            },
        ]);
        assert_eq!(client.resolve_name("AAPL").await, "AAPL Inc.");
        // A fallback to the symbol is not a real name, so it is looked up again
        assert!(!client.names().contains_key("QQQ"));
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

    #[test]
    fn browser_offers_the_major_etfs() {
        let stocks = StocksClient::available_stocks();
        for etf in ["SPY", "QQQ", "DIA"] {
            assert!(stocks.iter().any(|(symbol, _)| symbol == etf));
        }
    }
}
