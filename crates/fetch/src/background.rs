//! Background data fetching

use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::mpsc;

use api::news::NewsClient;
use api::stocks::StocksClient;
use api::weather::WeatherClient;
use api::{NewsProvider, StocksProvider, WeatherProvider};
use config::settings::Config;
use data::db::Database;
use data::models::{NewsItem, StockData, WeatherData, WeatherSource};

const MAX_HEADLINES_PER_FETCH: usize = 10;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchSource {
    News,
    Weather,
    Stocks,
}

/// Background fetcher that updates data asynchronously.
///
/// Each client is an error message if it could not be created, for example because
/// its API key is malformed. The message is reported on every fetch.
pub struct BackgroundFetcher<N = NewsClient, W = WeatherClient, S = StocksClient> {
    default_location: String,
    news_client: Result<N, String>,
    weather_client: Result<W, String>,
    stocks_client: Result<S, String>,
}

impl BackgroundFetcher {
    /// Create a new background fetcher. `cached_stocks` supply known company names.
    pub fn new(config: &Config, cached_stocks: &[StockData]) -> Self {
        let keys = config.api_keys();
        let stocks_client: Result<StocksClient, String> = create_client(keys.tiingo_api_key);
        if let Ok(client) = &stocks_client {
            client.remember_names(cached_stocks);
        }

        Self {
            default_location: config.general.default_location.clone(),
            news_client: create_client(keys.news_api_key),
            weather_client: create_client(keys.weather_api_key),
            stocks_client,
        }
    }
}

fn create_client<C>(key: Option<String>) -> Result<C, String>
where
    C: std::str::FromStr<Err: std::fmt::Display>,
{
    key.ok_or("API key is not set")?
        .parse()
        .map_err(|e: C::Err| e.to_string())
}

impl<N: NewsProvider, W: WeatherProvider, S: StocksProvider> BackgroundFetcher<N, W, S> {
    /// Fetch everything, sending updates through the channel.
    /// News comes first because the lead story decides the weather location; weather
    /// and stocks are then fetched concurrently.
    pub async fn fetch_all(
        &self,
        db: SharedDatabase,
        watchlist: Vec<String>,
        tx: mpsc::Sender<FetchUpdate>,
    ) {
        let news = self.fetch_news(&db, &tx).await;
        tokio::join!(
            self.fetch_weather(&news, &db, &tx),
            self.fetch_stocks(&watchlist, FetchUpdate::StocksUpdated, &db, &tx),
        );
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
        self.fetch_stocks(&symbols, FetchUpdate::StocksAdded, &db, &tx)
            .await;
        let _ = tx.send(FetchUpdate::Complete).await;
    }

    async fn fetch_news(
        &self,
        db: &SharedDatabase,
        tx: &mpsc::Sender<FetchUpdate>,
    ) -> Vec<NewsItem> {
        let result = match &self.news_client {
            Ok(client) => client
                .fetch_top_headlines("us", MAX_HEADLINES_PER_FETCH)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.clone()),
        };
        let error = match result {
            Ok(news) if !news.is_empty() => {
                let stored = news.clone();
                let saved = write_db(db, move |db| db.store_news(&stored)).await;
                let _ = tx.send(FetchUpdate::NewsUpdated(news.clone())).await;
                report_unsaved(tx, FetchSource::News, saved).await;
                return news;
            }
            // Keep showing the previous headlines
            Ok(_) => "No headlines returned".to_string(),
            Err(e) => e,
        };
        send_error(tx, FetchSource::News, &error).await;
        Vec::new()
    }

    async fn fetch_weather(
        &self,
        news: &[NewsItem],
        db: &SharedDatabase,
        tx: &mpsc::Sender<FetchUpdate>,
    ) {
        let client = match &self.weather_client {
            Ok(client) => client,
            Err(e) => {
                send_error(tx, FetchSource::Weather, e).await;
                return;
            }
        };

        let (mut location, mut source) = weather_target(news, &self.default_location);
        let mut result = client.fetch_weather(location).await;
        if result.is_err() && source == WeatherSource::NewsContext {
            (location, source) = (&self.default_location, WeatherSource::Default);
            result = client.fetch_weather(location).await;
        }

        match result {
            Ok(weather) => {
                // Stored under the requested location, which is what startup looks up:
                // the provider's own name for the place can differ
                let stored = WeatherData {
                    location: location.to_string(),
                    ..weather.clone()
                };
                let saved = write_db(db, move |db| db.upsert_weather(&stored)).await;
                let _ = tx.send(FetchUpdate::WeatherUpdated(weather, source)).await;
                report_unsaved(tx, FetchSource::Weather, saved).await;
            }
            Err(e) => {
                send_error(tx, FetchSource::Weather, &e.to_string()).await;
            }
        }
    }

    /// `on_success` selects whether the UI replaces or merges its stocks
    async fn fetch_stocks(
        &self,
        symbols: &[String],
        on_success: fn(Vec<StockData>) -> FetchUpdate,
        db: &SharedDatabase,
        tx: &mpsc::Sender<FetchUpdate>,
    ) {
        let result = match &self.stocks_client {
            Ok(client) => client
                .fetch_stocks(symbols)
                .await
                .map_err(|e| e.to_string()),
            Err(e) => Err(e.clone()),
        };
        match result {
            Ok(stocks) => {
                let stored = stocks.clone();
                let saved = write_db(db, move |db| {
                    stored.iter().try_for_each(|stock| db.upsert_stock(stock))
                })
                .await;
                let _ = tx.send(on_success(stocks)).await;
                report_unsaved(tx, FetchSource::Stocks, saved).await;
            }
            Err(e) => {
                send_error(tx, FetchSource::Stocks, &e).await;
            }
        }
    }
}

/// Run a database write on the blocking thread pool
async fn write_db<E: std::fmt::Display>(
    db: &SharedDatabase,
    write: impl FnOnce(&Database) -> Result<(), E> + Send + 'static,
) -> Result<(), String> {
    let db = Arc::clone(db);
    tokio::task::spawn_blocking(move || {
        // Writes are transactions, so a panic elsewhere leaves the data intact
        let db = db.lock().unwrap_or_else(PoisonError::into_inner);
        write(&db).map_err(|e| e.to_string())
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}

/// Report a failed fetch, for which there is no data
async fn send_error(tx: &mpsc::Sender<FetchUpdate>, source: FetchSource, message: &str) {
    let _ = tx
        .send(FetchUpdate::Error(source, message.to_string()))
        .await;
}

/// Report a failed save. Send this after the data, whose arrival clears errors.
async fn report_unsaved(
    tx: &mpsc::Sender<FetchUpdate>,
    source: FetchSource,
    saved: Result<(), String>,
) {
    if let Err(e) = saved {
        let message = format!("Not saved: {e}");
        let _ = tx.send(FetchUpdate::Error(source, message)).await;
    }
}

/// Pick the weather location: the lead story's location, else the configured default
pub fn weather_target<'a>(news: &'a [NewsItem], default: &'a str) -> (&'a str, WeatherSource) {
    match news.first().and_then(|item| item.location.as_deref()) {
        Some(location) => (location, WeatherSource::NewsContext),
        None => (default, WeatherSource::Default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::http::HttpError;
    use api::news::NewsApiError;
    use api::stocks::StocksApiError;
    use api::weather::WeatherApiError;
    use data::test_helpers::{
        create_test_news_item, create_test_stock_data, create_test_weather_data,
    };

    /// Answers every request without a network
    #[derive(Default)]
    struct Fake {
        news: Vec<NewsItem>,
        unknown_location: Option<&'static str>,
    }

    impl NewsProvider for Fake {
        async fn fetch_top_headlines(
            &self,
            _country: &str,
            limit: usize,
        ) -> Result<Vec<NewsItem>, NewsApiError> {
            Ok(self.news.iter().take(limit).cloned().collect())
        }
    }

    impl WeatherProvider for Fake {
        async fn fetch_weather(&self, location: &str) -> Result<WeatherData, WeatherApiError> {
            if self.unknown_location == Some(location) {
                return Err(HttpError::TooLarge.into());
            }
            // Like the real provider, answer with the bare city name
            let city = location.split(',').next().unwrap();
            Ok(create_test_weather_data(city))
        }
    }

    impl StocksProvider for Fake {
        async fn fetch_stocks(&self, symbols: &[String]) -> Result<Vec<StockData>, StocksApiError> {
            Ok(symbols.iter().map(|s| create_test_stock_data(s)).collect())
        }
    }

    fn fetcher(fake: fn() -> Fake) -> BackgroundFetcher<Fake, Fake, Fake> {
        BackgroundFetcher {
            default_location: "Austin, TX".to_string(),
            news_client: Ok(fake()),
            weather_client: Ok(fake()),
            stocks_client: Ok(fake()),
        }
    }

    fn database() -> SharedDatabase {
        Arc::new(Mutex::new(Database::in_memory().unwrap()))
    }

    async fn fetch_all<N: NewsProvider, W: WeatherProvider, S: StocksProvider>(
        fetcher: &BackgroundFetcher<N, W, S>,
        db: &SharedDatabase,
        watchlist: &[&str],
    ) -> Vec<FetchUpdate> {
        let (tx, mut rx) = mpsc::channel(32);
        let watchlist = watchlist.iter().map(|s| s.to_string()).collect();
        fetcher.fetch_all(Arc::clone(db), watchlist, tx).await;
        let mut updates = Vec::new();
        while let Some(update) = rx.recv().await {
            updates.push(update);
        }
        assert!(matches!(updates.last(), Some(FetchUpdate::Complete)));
        updates
    }

    fn weather(updates: &[FetchUpdate]) -> (&str, WeatherSource) {
        updates
            .iter()
            .find_map(|update| match update {
                FetchUpdate::WeatherUpdated(data, source) => {
                    Some((data.location.as_str(), *source))
                }
                _ => None,
            })
            .expect("weather update")
    }

    fn errors(updates: &[FetchUpdate]) -> Vec<(FetchSource, &str)> {
        updates
            .iter()
            .filter_map(|update| match update {
                FetchUpdate::Error(source, message) => Some((*source, message.as_str())),
                _ => None,
            })
            .collect()
    }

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
    async fn results_are_sent_and_stored() {
        let db = database();
        let fetcher = fetcher(|| Fake {
            news: vec![news_at(Some("Boston, MA"))],
            ..Fake::default()
        });
        let updates = fetch_all(&fetcher, &db, &["SPY"]).await;

        assert_eq!(weather(&updates), ("Boston", WeatherSource::NewsContext));
        assert!(errors(&updates).is_empty());

        let db = db.lock().unwrap();
        assert_eq!(db.get_latest_news(10).unwrap().len(), 1);
        // Found again under the location that was asked for, not the provider's name
        assert!(db.get_weather("Boston, MA").unwrap().is_some());
        db.add_to_watchlist("SPY").unwrap();
        assert_eq!(db.get_watchlist_stocks().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn unknown_story_location_falls_back_to_the_default() {
        let fetcher = fetcher(|| Fake {
            news: vec![news_at(Some("Atlantis"))],
            unknown_location: Some("Atlantis"),
        });
        let updates = fetch_all(&fetcher, &database(), &[]).await;
        assert_eq!(weather(&updates), ("Austin", WeatherSource::Default));
    }

    #[tokio::test]
    async fn empty_headlines_keep_the_cache() {
        let db = database();
        db.lock()
            .unwrap()
            .store_news(&[create_test_news_item("Cached")])
            .unwrap();
        let updates = fetch_all(&fetcher(Fake::default), &db, &[]).await;

        assert_eq!(
            errors(&updates),
            [(FetchSource::News, "No headlines returned")]
        );
        assert_eq!(db.lock().unwrap().get_latest_news(10).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn empty_watchlist_fetches_no_stocks() {
        let updates = fetch_all(&fetcher(Fake::default), &database(), &[]).await;
        assert!(updates
            .iter()
            .any(|u| matches!(u, FetchUpdate::StocksUpdated(stocks) if stocks.is_empty())));
    }

    #[tokio::test]
    async fn data_that_cannot_be_saved_is_shown_with_an_error() {
        let db = database();
        db.lock()
            .unwrap()
            .execute_batch("DROP TABLE news; DROP TABLE weather; DROP TABLE stocks")
            .unwrap();
        let fetcher = fetcher(|| Fake {
            news: vec![news_at(None)],
            ..Fake::default()
        });
        let updates = fetch_all(&fetcher, &db, &["SPY"]).await;

        for source in [FetchSource::News, FetchSource::Weather, FetchSource::Stocks] {
            let data = updates.iter().position(|update| match update {
                FetchUpdate::NewsUpdated(_) => source == FetchSource::News,
                FetchUpdate::WeatherUpdated(..) => source == FetchSource::Weather,
                FetchUpdate::StocksUpdated(_) => source == FetchSource::Stocks,
                _ => false,
            });
            let error = updates.iter().position(|update| {
                matches!(update, FetchUpdate::Error(s, message)
                    if *s == source && message.starts_with("Not saved: "))
            });
            // Data clears its panel's error, so the error has to come second
            assert!(data.is_some() && error > data, "{source:?}: {updates:?}");
        }
    }

    #[tokio::test]
    async fn unusable_api_keys_are_reported_to_their_panels() {
        let mut config = Config::default();
        config.apis.news_api_key = Some("\"quoted\"".to_string());
        let updates = fetch_all(&BackgroundFetcher::new(&config, &[]), &database(), &[]).await;
        assert_eq!(
            errors(&updates),
            [
                (FetchSource::News, "API key contains invalid characters"),
                (FetchSource::Weather, "API key is not set"),
                (FetchSource::Stocks, "API key is not set"),
            ]
        );
    }

    #[tokio::test]
    async fn write_db_returns_errors_and_survives_a_poisoned_lock() {
        let db = database();
        let poisoner = Arc::clone(&db);
        let _ = std::thread::spawn(move || {
            let _guard = poisoner.lock().unwrap();
            panic!("poison the lock");
        })
        .join();

        assert_eq!(write_db(&db, |_| Ok::<_, String>(())).await, Ok(()));
        assert_eq!(
            write_db(&db, |_| Err("disk full")).await,
            Err("disk full".to_string())
        );
        let panicked = write_db(&db, |_| -> Result<(), String> { panic!("bug") }).await;
        assert!(panicked.is_err());
    }
}
