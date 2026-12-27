//! Background data fetching

use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

use api::news::NewsClient;
use api::stocks::StocksClient;
use api::weather::WeatherClient;
use api::{NewsProvider, StocksProvider, WeatherProvider};
use chrono::NaiveDate;
use config::settings::{default_watchlist, Config};
use data::db::Database;
use data::models::{NewsItem, StockData, WeatherData, WeatherSource};

const MAX_HEADLINES_PER_FETCH: u32 = 10;

type SharedDatabase = Arc<Mutex<Database>>;

/// Messages sent from background fetcher to UI
#[derive(Debug, Clone)]
pub enum FetchUpdate {
    /// News data has been updated
    NewsUpdated(Vec<NewsItem>),
    /// Weather data has been updated with source context
    WeatherUpdated(WeatherData, WeatherSource),
    /// Stocks data has been updated (full refresh: replaces all)
    StocksUpdated(Vec<StockData>),
    /// Additional stocks fetched (incremental: merges into existing)
    StocksAdded(Vec<StockData>),
    /// A fetch from the given source failed with this message
    Error(FetchSource, String),
    /// All fetches complete
    Complete,
}

/// Source of a fetch error
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchSource {
    News,
    Weather,
    Stocks,
}

/// Background fetcher that updates data asynchronously
pub struct BackgroundFetcher {
    config: Config,
    news_client: Option<NewsClient>,
    weather_client: Option<WeatherClient>,
    stocks_client: Option<StocksClient>,
}

impl BackgroundFetcher {
    /// Create a new background fetcher
    pub fn new(config: Config) -> Self {
        let news_client = config.apis.news_api_key.as_ref().and_then(|key| {
            key.parse::<NewsClient>()
                .map_err(|e| eprintln!("Warning: failed to create news client: {}", e))
                .ok()
        });

        let weather_client = config.apis.weather_api_key.as_ref().and_then(|key| {
            key.parse::<WeatherClient>()
                .map_err(|e| eprintln!("Warning: failed to create weather client: {}", e))
                .ok()
        });

        let stocks_client = config.apis.tiingo_api_key.as_ref().and_then(|key| {
            key.parse::<StocksClient>()
                .map_err(|e| eprintln!("Warning: failed to create stocks client: {}", e))
                .ok()
        });

        Self {
            config,
            news_client,
            weather_client,
            stocks_client,
        }
    }

    /// Run a database write on the blocking thread pool
    async fn write_db(db: &SharedDatabase, write: impl FnOnce(&Database) + Send + 'static) {
        let db = Arc::clone(db);
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(db) = db.lock() {
                write(&db);
            }
        })
        .await;
    }

    /// Fetch weather data, store it, and send the result via channel
    async fn fetch_weather_task(
        client: &(impl WeatherProvider + Send + Sync),
        location: &str,
        source: WeatherSource,
        db: &SharedDatabase,
        tx: &mpsc::Sender<FetchUpdate>,
    ) {
        let update = match client.fetch_weather(location).await {
            Ok(data) => {
                let stored = data.clone();
                Self::write_db(db, move |db| {
                    if let Err(e) = db.upsert_weather(&stored) {
                        eprintln!("Warning: failed to store weather in database: {}", e);
                    }
                })
                .await;
                FetchUpdate::WeatherUpdated(data, source)
            }
            Err(e) => FetchUpdate::Error(FetchSource::Weather, e.to_string()),
        };
        let _ = tx.send(update).await;
    }

    /// Fetch stock data, store it, and send the result via channel.
    /// `on_success` selects whether the UI replaces or merges its stocks.
    async fn fetch_stocks_task(
        client: &(impl StocksProvider + Send + Sync),
        symbols: &[String],
        on_success: fn(Vec<StockData>) -> FetchUpdate,
        db: &SharedDatabase,
        tx: &mpsc::Sender<FetchUpdate>,
    ) {
        let update = match client.fetch_stocks(symbols).await {
            Ok(stocks) => {
                let stored = stocks.clone();
                Self::write_db(db, move |db| {
                    for stock in &stored {
                        if let Err(e) = db.upsert_stock(stock) {
                            eprintln!(
                                "Warning: failed to store stock {} in database: {}",
                                stock.symbol, e
                            );
                        }
                    }
                })
                .await;
                on_success(stocks)
            }
            Err(e) => FetchUpdate::Error(FetchSource::Stocks, e.to_string()),
        };
        let _ = tx.send(update).await;
    }

    /// Start background fetch, sending updates through channel.
    /// News is fetched first (needed for weather location extraction),
    /// then weather and stocks are fetched concurrently.
    pub async fn fetch_all(
        &self,
        db: SharedDatabase,
        watchlist: Vec<String>,
        from_date: Option<NaiveDate>,
        tx: mpsc::Sender<FetchUpdate>,
    ) {
        let mut news = Vec::new();
        if let Some(client) = &self.news_client {
            let update = match client
                .fetch_top_headlines_with_date(
                    Some("us"),
                    None,
                    Some(MAX_HEADLINES_PER_FETCH),
                    from_date,
                )
                .await
            {
                Ok(items) => {
                    let stored = items.clone();
                    Self::write_db(&db, move |db| {
                        if let Err(e) = db.replace_news(&stored) {
                            eprintln!("Warning: failed to store news in database: {}", e);
                        }
                    })
                    .await;
                    news = items.clone();
                    FetchUpdate::NewsUpdated(items)
                }
                Err(e) => FetchUpdate::Error(FetchSource::News, e.to_string()),
            };
            if tx.send(update).await.is_err() {
                return;
            }
        }

        let weather = async {
            if let Some(client) = &self.weather_client {
                let (location, source) =
                    weather_target(&news, &self.config.general.default_location);
                Self::fetch_weather_task(client, location, source, &db, &tx).await;
            }
        };
        let stocks = async {
            if let Some(client) = &self.stocks_client {
                let symbols = if watchlist.is_empty() {
                    default_watchlist()
                } else {
                    watchlist
                };
                Self::fetch_stocks_task(client, &symbols, FetchUpdate::StocksUpdated, &db, &tx)
                    .await;
            }
        };
        tokio::join!(weather, stocks);

        let _ = tx.send(FetchUpdate::Complete).await;
    }

    /// Fetch stocks only for specific symbols (used after auto-populate adds new stocks)
    /// Sends `StocksAdded` instead of `StocksUpdated` so the UI merges rather than replaces.
    pub async fn fetch_stocks_only(
        &self,
        symbols: Vec<String>,
        db: SharedDatabase,
        tx: mpsc::Sender<FetchUpdate>,
    ) {
        if let Some(client) = &self.stocks_client {
            Self::fetch_stocks_task(client, &symbols, FetchUpdate::StocksAdded, &db, &tx).await;
        }

        let _ = tx.send(FetchUpdate::Complete).await;
    }
}

/// Pick the weather location: the lead story's location, else the configured default
fn weather_target<'a>(news: &'a [NewsItem], default: &'a str) -> (&'a str, WeatherSource) {
    match news.first().and_then(|item| item.location.as_deref()) {
        Some(location) => (location, WeatherSource::NewsContext),
        None => (default, WeatherSource::Default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use data::test_helpers::create_test_news_item;

    fn news_at(location: Option<&str>) -> NewsItem {
        NewsItem {
            location: location.map(str::to_string),
            ..create_test_news_item("Headline")
        }
    }

    #[test]
    fn weather_follows_the_lead_story() {
        let news = [news_at(Some("Boston, MA")), news_at(Some("Seattle, WA"))];
        assert_eq!(
            weather_target(&news, "Miami, FL"),
            ("Boston, MA", WeatherSource::NewsContext)
        );
    }

    #[test]
    fn weather_uses_default_without_a_lead_location() {
        let expected = ("Miami, FL", WeatherSource::Default);
        assert_eq!(weather_target(&[], "Miami, FL"), expected);

        let news = [news_at(None), news_at(Some("Seattle, WA"))];
        assert_eq!(weather_target(&news, "Miami, FL"), expected);
    }

    #[tokio::test]
    async fn fetch_all_without_clients_only_completes() {
        let db = Arc::new(Mutex::new(Database::in_memory().unwrap()));
        let (tx, mut rx) = mpsc::channel(4);

        BackgroundFetcher::new(Config::default())
            .fetch_all(db, Vec::new(), None, tx)
            .await;

        assert!(matches!(rx.recv().await, Some(FetchUpdate::Complete)));
        assert!(rx.recv().await.is_none());
    }
}
