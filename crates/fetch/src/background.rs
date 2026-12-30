//! Background data fetching

use futures::future::join_all;
use std::fmt::Display;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::mpsc;

use api::github::GithubClient;
use api::http::{http_client, Client};
use api::stocks::StocksClient;
use api::weather::WeatherClient;
use api::{StocksProvider, WeatherProvider};
use config::settings::{ApiKeys, Config};
use config::ApiKey;
use connectors::{Connector, Fetched};
use data::db::Database;
use data::models::{NewsItem, Project, StockData, WeatherData};
use jiff::Timestamp;

/// A command or server that never answers must not keep the refresh running
const CONNECTOR_DEADLINE: Duration = Duration::from_secs(45);

pub type SharedDatabase = Arc<Mutex<Database>>;

/// Messages sent from background fetcher to UI
#[derive(Debug, Clone)]
pub enum FetchUpdate {
    /// The current stories of the connector with this name
    NewsUpdated(String, Vec<NewsItem>),
    /// The reader's current GitHub projects
    ProjectsUpdated(Vec<Project>),
    /// Weather for the default location has been updated
    WeatherUpdated(WeatherData),
    /// Stocks data has been updated (full refresh: replaces all)
    StocksUpdated(Vec<StockData>),
    /// Additional stocks fetched (incremental: merges into existing)
    StocksAdded(Vec<StockData>),
    /// A fetch from the given source failed with this message
    Error(FetchSource, String),
    /// All fetches complete
    Complete,
}

/// What to fetch
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchRequest {
    /// News, projects, weather and the stocks of this watchlist
    All(Vec<String>),
    /// Only these stocks, to add to the ones on screen
    Stocks(Vec<String>),
}

/// Source of a fetch error
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchSource {
    /// The connector with this name
    Connector(String),
    Projects,
    Weather,
    Stocks,
    /// Stocks that are added to the ones on screen
    AddedStocks,
}

/// Background fetcher that updates data asynchronously.
///
/// Each client is an error message if it could not be created, for example because
/// its API key is missing. The message is reported on every fetch.
pub struct BackgroundFetcher<W = WeatherClient, S = StocksClient> {
    default_location: String,
    connectors: Vec<NamedConnector>,
    /// Absent if no GitHub user is set
    github: Option<Result<GithubClient, String>>,
    weather_client: Result<W, String>,
    stocks_client: Result<S, String>,
}

struct NamedConnector {
    name: String,
    connector: Result<Box<dyn Connector>, String>,
}

impl BackgroundFetcher {
    /// Create a new background fetcher. `cached_stocks` supply known company names.
    pub fn new(config: &Config, cached_stocks: &[StockData]) -> Self {
        let keys = config.api_keys();
        // Creating one takes tens of milliseconds, and clones share their connections
        let client = http_client().map_err(|e| e.to_string());
        let client = client.as_ref().map_err(String::clone);
        let stocks_client = client.clone().and_then(|client| {
            let key = required(&keys.tiingo, "TIINGO_API_KEY")?;
            Ok(StocksClient::new(client.clone(), key))
        });
        if let Ok(client) = &stocks_client {
            client.remember_names(cached_stocks);
        }

        Self {
            default_location: config.general.default_location.clone(),
            connectors: build_connectors(config, &keys, &client),
            github: config.github.user().map(|user| {
                GithubClient::new(client.clone()?.clone(), user).map_err(|e| e.to_string())
            }),
            weather_client: client.clone().and_then(|client| {
                let key = required(&keys.weather, "WEATHER_API_KEY")?;
                Ok(WeatherClient::new(client.clone(), key))
            }),
            stocks_client,
        }
    }
}

fn build_connectors(
    config: &Config,
    keys: &ApiKeys,
    client: &Result<&Client, String>,
) -> Vec<NamedConnector> {
    let build = |entry| connectors::build(entry, keys, client.clone()?);
    let active = config.active_connectors().into_iter();
    active
        .map(|entry| match entry {
            Ok(entry) => NamedConnector {
                name: entry.name().to_string(),
                connector: build(entry),
            },
            Err(refused) => NamedConnector {
                name: refused.place,
                connector: Err(refused.reason),
            },
        })
        .collect()
}

fn required(key: &Option<ApiKey>, name: &str) -> Result<ApiKey, String> {
    let missing = || format!("{name} is missing or invalid");
    key.clone().ok_or_else(missing)
}

impl<W: WeatherProvider, S: StocksProvider> BackgroundFetcher<W, S> {
    /// Carry out a request, sending updates through the channel
    pub async fn run(
        &self,
        request: FetchRequest,
        db: SharedDatabase,
        tx: mpsc::Sender<FetchUpdate>,
    ) {
        match request {
            FetchRequest::All(watchlist) => {
                tokio::join!(
                    join_all(self.connectors.iter().map(|c| fetch_connector(c, &db, &tx))),
                    self.fetch_projects(&db, &tx),
                    self.fetch_weather(&db, &tx),
                    self.fetch_stocks(
                        &watchlist,
                        FetchSource::Stocks,
                        FetchUpdate::StocksUpdated,
                        &db,
                        &tx
                    ),
                );
            }
            // Sent as added, so the interface merges them with the stocks it shows
            FetchRequest::Stocks(symbols) => {
                let source = FetchSource::AddedStocks;
                self.fetch_stocks(&symbols, source, FetchUpdate::StocksAdded, &db, &tx)
                    .await;
            }
        }
        let _ = tx.send(FetchUpdate::Complete).await;
    }

    /// Look up the weather for a place, without storing it
    pub async fn weather_for(&self, location: &str) -> Result<WeatherData, String> {
        let client = self.weather_client.as_ref()?;
        client
            .fetch_weather(location)
            .await
            .map_err(|e| describe(&e, e.is_unauthorized(), "WEATHER_API_KEY"))
    }

    async fn fetch_projects(&self, db: &SharedDatabase, tx: &mpsc::Sender<FetchUpdate>) {
        let result = match &self.github {
            None => return,
            Some(Ok(client)) => {
                let projects = client.fetch_projects().await;
                projects
                    .map(|projects| (client.user().to_string(), projects))
                    .map_err(|e| e.to_string())
            }
            Some(Err(e)) => Err(e.clone()),
        };
        match result {
            Ok((user, projects)) => {
                let update = FetchUpdate::ProjectsUpdated(projects.clone());
                let save = move |db: &Database| db.set_projects(&user, &projects);
                publish(db, tx, FetchSource::Projects, update, None, save).await;
            }
            Err(e) => send_error(tx, FetchSource::Projects, e).await,
        }
    }

    async fn fetch_weather(&self, db: &SharedDatabase, tx: &mpsc::Sender<FetchUpdate>) {
        let location = &self.default_location;
        match self.weather_for(location).await {
            Ok(weather) => {
                // Stored under the requested location, which is what startup looks up:
                // the provider's own name for the place can differ
                let stored = WeatherData {
                    location: location.clone(),
                    ..weather.clone()
                };
                let update = FetchUpdate::WeatherUpdated(weather);
                let save = move |db: &Database| db.upsert_weather(&stored);
                publish(db, tx, FetchSource::Weather, update, None, save).await;
            }
            Err(e) => send_error(tx, FetchSource::Weather, format!("{location}: {e}")).await,
        }
    }

    /// `on_success` selects whether the UI replaces or merges its stocks
    async fn fetch_stocks(
        &self,
        symbols: &[String],
        source: FetchSource,
        on_success: fn(Vec<StockData>) -> FetchUpdate,
        db: &SharedDatabase,
        tx: &mpsc::Sender<FetchUpdate>,
    ) {
        let result = match &self.stocks_client {
            Ok(client) => client
                .fetch_stocks(symbols)
                .await
                .map_err(|e| describe(&e, e.is_unauthorized(), "TIINGO_API_KEY")),
            Err(e) => Err(e.clone()),
        };
        match result {
            Ok(stocks) => {
                let problem = without_quotes(symbols, &stocks);
                let update = on_success(stocks.clone());
                let save = move |db: &Database| db.upsert_stocks(&stocks);
                publish(db, tx, source, update, problem, save).await;
            }
            Err(e) => send_error(tx, source, e).await,
        }
    }
}

async fn fetch_connector(
    NamedConnector { name, connector }: &NamedConnector,
    db: &SharedDatabase,
    tx: &mpsc::Sender<FetchUpdate>,
) {
    let source = FetchSource::Connector(name.clone());
    let result = match connector {
        Ok(connector) => match tokio::time::timeout(CONNECTOR_DEADLINE, connector.fetch()).await {
            Ok(result) => result.map_err(|e| e.to_string()),
            Err(_) => Err(format!(
                "No answer within {} seconds",
                CONNECTOR_DEADLINE.as_secs()
            )),
        },
        Err(e) => Err(e.clone()),
    };
    let Fetched {
        stories,
        problem,
        notes,
    } = match result {
        Ok(fetched) => fetched,
        // The previous stories stay on screen
        Err(e) => return send_error(tx, source, e).await,
    };

    for note in notes {
        log::info!("{name}: {note}");
    }

    let now = Timestamp::now();
    let items = NewsItem::batch(stories, name, now);
    let (batch, connector) = (items.clone(), name.clone());
    // Storing adds what earlier fetches know about the same stories
    let store = move |db: &Database| {
        if batch.is_empty() {
            db.set_batch_time(&connector, now)?;
        }
        db.store_news(&batch)
    };
    let (items, unsaved) = match write_db(db, store).await {
        Ok(stored) => (stored, None),
        Err(e) => (items, Some(unsaved(e))),
    };
    let _ = tx.send(FetchUpdate::NewsUpdated(name.clone(), items)).await;
    send_problems(tx, source, [problem, unsaved]).await;
}

async fn send_problems(
    tx: &mpsc::Sender<FetchUpdate>,
    source: FetchSource,
    problems: [Option<String>; 2],
) {
    let problems: Vec<String> = problems.into_iter().flatten().collect();
    if !problems.is_empty() {
        send_error(tx, source, problems.join("; ")).await;
    }
}

fn unsaved(error: String) -> String {
    format!("Not saved: {error}")
}

/// Describe a failed request, naming the key to check if the provider refused it
fn describe(error: &impl Display, unauthorized: bool, key: &str) -> String {
    if unauthorized {
        format!("Check {key}. {error}")
    } else {
        error.to_string()
    }
}

/// Name the requested symbols that have no quote, which are most likely typing errors
fn without_quotes(symbols: &[String], stocks: &[StockData]) -> Option<String> {
    let missing: Vec<&str> = symbols
        .iter()
        .map(String::as_str)
        .filter(|symbol| !stocks.iter().any(|stock| stock.symbol == *symbol))
        .collect();
    (!missing.is_empty()).then(|| format!("No quote for {}", missing.join(", ")))
}

/// Save fetched data and send it, then report any problem with it. The data goes first,
/// because its arrival clears its panel's error.
async fn publish<E: Display>(
    db: &SharedDatabase,
    tx: &mpsc::Sender<FetchUpdate>,
    source: FetchSource,
    update: FetchUpdate,
    problem: Option<String>,
    save: impl FnOnce(&Database) -> Result<(), E> + Send + 'static,
) {
    let saved = write_db(db, save).await;
    let _ = tx.send(update).await;

    send_problems(tx, source, [problem, saved.err().map(unsaved)]).await;
}

/// Run a database write on the blocking thread pool
async fn write_db<T: Send + 'static, E: Display>(
    db: &SharedDatabase,
    write: impl FnOnce(&Database) -> Result<T, E> + Send + 'static,
) -> Result<T, String> {
    let db = Arc::clone(db);
    tokio::task::spawn_blocking(move || {
        // Writes are transactions, so a panic elsewhere leaves the data intact
        let db = db.lock().unwrap_or_else(PoisonError::into_inner);
        write(&db).map_err(|e| e.to_string())
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}

async fn send_error(tx: &mpsc::Sender<FetchUpdate>, source: FetchSource, message: String) {
    match &source {
        FetchSource::Connector(name) => log::warn!("{name} fetch: {message}"),
        source => log::warn!("{source:?} fetch: {message}"),
    }
    let _ = tx.send(FetchUpdate::Error(source, message)).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::http::HttpError;
    use api::test_server::serve_each;
    use config::feed::ConnectorConfig;
    use connectors::ConnectorError;
    use data::models::Story;
    use data::test_helpers::{create_test_stock_data, create_test_story, create_test_weather_data};
    use futures::future::{BoxFuture, FutureExt};

    /// Answers every request without a network
    #[derive(Default)]
    struct Fake {
        unknown_location: bool,
        unknown_symbol: Option<&'static str>,
    }

    /// Gives these headlines, or never answers if there are none to give
    struct FakeConnector(Option<&'static [&'static str]>);

    impl Connector for FakeConnector {
        fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
            match self.0 {
                Some(headlines) => {
                    let stories = headlines.iter().map(|h| Story {
                        score: Some(10),
                        ..create_test_story(h)
                    });
                    let fetched = Fetched::from(stories.collect::<Vec<_>>());
                    std::future::ready(Ok(fetched)).boxed()
                }
                None => std::future::pending().boxed(),
            }
        }
    }

    /// Gives one story and says that others are missing
    struct Partial;

    impl Connector for Partial {
        fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
            let fetched = Fetched {
                problem: Some("9 of 10 stories missing".to_string()),
                ..Fetched::from(vec![create_test_story("Only one")])
            };
            std::future::ready(Ok(fetched)).boxed()
        }
    }

    fn connector(name: &str, headlines: Option<&'static [&'static str]>) -> NamedConnector {
        NamedConnector {
            name: name.to_string(),
            connector: Ok(Box::new(FakeConnector(headlines))),
        }
    }

    fn failing(name: &str, message: &str) -> NamedConnector {
        NamedConnector {
            name: name.to_string(),
            connector: Err(message.to_string()),
        }
    }

    impl WeatherProvider for Fake {
        async fn fetch_weather(&self, location: &str) -> Result<WeatherData, HttpError> {
            if self.unknown_location {
                return Err(HttpError::TooLarge);
            }
            // Like the real provider, answer with the bare city name
            let city = location.split(',').next().unwrap();
            Ok(create_test_weather_data(city))
        }
    }

    impl StocksProvider for Fake {
        async fn fetch_stocks(&self, symbols: &[String]) -> Result<Vec<StockData>, HttpError> {
            Ok(symbols
                .iter()
                .filter(|s| self.unknown_symbol != Some(s.as_str()))
                .map(|s| create_test_stock_data(s))
                .collect())
        }
    }

    fn fetcher(fake: fn() -> Fake) -> BackgroundFetcher<Fake, Fake> {
        BackgroundFetcher {
            default_location: "Austin, TX".to_string(),
            connectors: vec![connector("site", Some(&["Headline"]))],
            github: None,
            weather_client: Ok(fake()),
            stocks_client: Ok(fake()),
        }
    }

    fn database() -> SharedDatabase {
        Arc::new(Mutex::new(Database::in_memory().unwrap()))
    }

    async fn fetch_all<W: WeatherProvider, S: StocksProvider>(
        fetcher: &BackgroundFetcher<W, S>,
        db: &SharedDatabase,
        watchlist: &[&str],
    ) -> Vec<FetchUpdate> {
        let (tx, mut rx) = mpsc::channel(32);
        let request = FetchRequest::All(watchlist.iter().map(|s| s.to_string()).collect());
        fetcher.run(request, Arc::clone(db), tx).await;
        let mut updates = Vec::new();
        while let Some(update) = rx.recv().await {
            updates.push(update);
        }
        assert!(matches!(updates.last(), Some(FetchUpdate::Complete)));
        updates
    }

    fn errors(updates: &[FetchUpdate]) -> Vec<(FetchSource, &str)> {
        updates
            .iter()
            .filter_map(|update| match update {
                FetchUpdate::Error(source, message) => Some((source.clone(), message.as_str())),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn results_are_sent_and_stored() {
        let db = database();
        let fetcher = fetcher(Fake::default);
        let updates = fetch_all(&fetcher, &db, &["SPY"]).await;

        let weather = updates.iter().find_map(|update| match update {
            FetchUpdate::WeatherUpdated(weather) => Some(weather.location.as_str()),
            _ => None,
        });
        assert_eq!(weather, Some("Austin"));
        assert!(errors(&updates).is_empty());

        let db = db.lock().unwrap();
        assert_eq!(db.get_latest_news().unwrap().len(), 1);
        // Found again under the location that was asked for, not the provider's name
        assert!(db.get_weather("Austin, TX").unwrap().is_some());
        db.add_to_watchlist("SPY").unwrap();
        assert_eq!(db.get_watchlist_stocks().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn projects_are_stored_and_a_failure_keeps_them() {
        let db = database();
        let mut fetcher = fetcher(Fake::default);
        let answer = r#"[{"name": "app", "language": "Rust", "fork": false}]"#;
        let (url, _) = serve_each(&[
            ("200 OK", "", answer),
            ("500 Internal Server Error", "", "Oops"),
        ]);
        fetcher.github = Some(Ok(GithubClient::for_test(&url, "ana").unwrap()));
        let expected = [Project {
            name: "app".to_string(),
            words: vec!["Rust".to_string()],
        }];

        let updates = fetch_all(&fetcher, &db, &[]).await;
        assert!(updates
            .iter()
            .any(|u| matches!(u, FetchUpdate::ProjectsUpdated(p) if *p == expected)));
        let updates = fetch_all(&fetcher, &db, &[]).await;
        let error = "HTTP 500 Internal Server Error: Oops";
        assert_eq!(errors(&updates), [(FetchSource::Projects, error)]);
        assert_eq!(db.lock().unwrap().get_projects("ana").unwrap(), expected);
    }

    #[test]
    fn projects_are_fetched_only_for_a_valid_user() {
        let github = |text: &str| {
            let config: Config = toml::from_str(text).unwrap();
            BackgroundFetcher::new(&config, &[]).github
        };
        assert!(github("[github.projects]\napp = ['tui']").is_none());
        assert!(matches!(github("[github]\nuser = 'ana'"), Some(Ok(_))));
        assert!(matches!(github("[github]\nuser = 'a/b'"), Some(Err(_))));
    }

    #[tokio::test]
    async fn added_stocks_are_merged_and_nothing_else_is_fetched() {
        let (tx, mut rx) = mpsc::channel(32);
        fetcher(Fake::default)
            .run(FetchRequest::Stocks(vec!["TSLA".into()]), database(), tx)
            .await;
        match rx.recv().await {
            Some(FetchUpdate::StocksAdded(stocks)) => assert_eq!(stocks[0].symbol, "TSLA"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(rx.recv().await, Some(FetchUpdate::Complete)));
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn problems_name_the_location_and_symbols() {
        let fetcher = fetcher(|| Fake {
            unknown_location: true,
            unknown_symbol: Some("APPL"),
        });
        let updates = fetch_all(&fetcher, &database(), &["SPY", "APPL"]).await;
        let mut errors = errors(&updates);
        errors.sort_by_key(|(source, _)| *source == FetchSource::Stocks);
        assert_eq!(
            errors,
            [
                (FetchSource::Weather, "Austin, TX: Response is too large"),
                (FetchSource::Stocks, "No quote for APPL"),
            ]
        );
        assert!(updates
            .iter()
            .any(|u| matches!(u, FetchUpdate::StocksUpdated(stocks) if stocks.len() == 1)));
    }

    #[test]
    fn a_refused_key_is_named() {
        assert_eq!(describe(&"HTTP 401", true, "KEY"), "Check KEY. HTTP 401");
        assert_eq!(describe(&"HTTP 500", false, "KEY"), "HTTP 500");
    }

    #[test]
    fn saved_company_names_are_remembered() {
        let mut config = Config::default();
        config.apis.tiingo_api_key = Some("key".to_string());
        let fetcher = BackgroundFetcher::new(&config, &[create_test_stock_data("SPY")]);
        let client = fetcher.stocks_client.ok().unwrap();
        assert_eq!(client.known_name("SPY").as_deref(), Some("SPY Inc."));
    }

    fn stories(updates: &[FetchUpdate]) -> Vec<(&str, &[NewsItem])> {
        updates
            .iter()
            .filter_map(|update| match update {
                FetchUpdate::NewsUpdated(name, items) => Some((name.as_str(), items.as_slice())),
                _ => None,
            })
            .collect()
    }

    #[tokio::test(start_paused = true)]
    async fn connectors_do_not_hold_each_other_up() {
        let mut fetcher = fetcher(Fake::default);
        fetcher.connectors = vec![
            connector("stuck", None),
            failing("broken", "Unknown type"),
            connector("empty", Some(&[])),
            connector("site", Some(&["Headline"])),
        ];
        let db = database();
        let read = NewsItem::new(create_test_story("Read by now"), "empty", Timestamp::now());
        db.lock().unwrap().store_news(&[read]).unwrap();
        let start = tokio::time::Instant::now();
        let updates = fetch_all(&fetcher, &db, &[]).await;
        assert!(start.elapsed() < std::time::Duration::from_secs(60));

        let site = |name: &str| FetchSource::Connector(name.to_string());
        assert_eq!(
            errors(&updates),
            [
                (site("broken"), "Unknown type"),
                (site("stuck"), "No answer within 45 seconds"),
            ]
        );
        let mut stories = stories(&updates);
        stories.sort_by_key(|(name, _)| *name);
        assert_eq!(stories[0], ("empty", &[][..]));
        assert_eq!(stories[1].1[0].connector, "site");
        assert_eq!(db.lock().unwrap().get_latest_news().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn stories_come_with_what_earlier_fetches_saw() {
        let db = database();
        let hours_ago = Timestamp::now() - jiff::SignedDuration::from_hours(2);
        let before = Story {
            score: Some(4),
            ..create_test_story("Headline")
        };
        let before = NewsItem::new(before, "site", hours_ago);
        db.lock().unwrap().store_news(&[before]).unwrap();

        let updates = fetch_all(&fetcher(Fake::default), &db, &[]).await;
        let item = &stories(&updates)[0].1[0];
        assert_eq!(item.earlier.unwrap().score, Some(4));
        assert_eq!(item.published_at, hours_ago, "first seen then");
    }

    #[test]
    fn connectors_that_cannot_be_built_are_reported_by_name_or_place() {
        let config: Config = toml::from_str(
            "[[connectors]]\ntype = 'hackernews'\n\
             [[connectors]]\ntype = 'hackernews'\nlist = 'show'\n\
             [[connectors]]\ntype = 'hackernews'\nname = 'Show HN'\nweight = 'high'",
        )
        .unwrap();
        let built = BackgroundFetcher::new(&config, &[]).connectors;
        let built: Vec<_> = built
            .iter()
            .map(|c| (c.name.as_str(), c.connector.as_ref().err()))
            .collect();
        let taken = "Give it a `name` of its own: \"hackernews\" is taken".to_string();
        let mistake = "`weight` must be a number".to_string();
        assert_eq!(
            built,
            [
                ("hackernews", None),
                ("connector 2", Some(&taken)),
                ("Show HN", Some(&mistake))
            ]
        );
    }

    #[tokio::test]
    async fn stories_and_what_is_wrong_with_them_both_arrive() {
        let mut fetcher = fetcher(Fake::default);
        fetcher.connectors[0].connector = Ok(Box::new(Partial));
        let db = database();
        let updates = fetch_all(&fetcher, &db, &[]).await;
        assert_eq!(stories(&updates)[0].1.len(), 1);
        let site = FetchSource::Connector("site".to_string());
        assert_eq!(
            errors(&updates),
            [(site.clone(), "9 of 10 stories missing")]
        );

        db.lock().unwrap().execute_batch("DROP TABLE news").unwrap();
        let updates = fetch_all(&fetcher, &db, &[]).await;
        let (_, message) = errors(&updates)[0];
        assert!(message.starts_with("9 of 10 stories missing; Not saved: "));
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
        let fetcher = fetcher(Fake::default);
        let updates = fetch_all(&fetcher, &db, &["SPY"]).await;

        let site = FetchSource::Connector("site".to_string());
        for source in [site.clone(), FetchSource::Weather, FetchSource::Stocks] {
            let data = updates.iter().position(|update| match update {
                FetchUpdate::NewsUpdated(..) => source == site,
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
        config.connectors = vec![ConnectorConfig::new(config::feed::NEWSAPI)];
        let updates = fetch_all(&BackgroundFetcher::new(&config, &[]), &database(), &[]).await;
        assert_eq!(
            errors(&updates),
            [
                (
                    FetchSource::Connector("newsapi".to_string()),
                    "Check its settings: NEWS_API_KEY is missing or invalid"
                ),
                (
                    FetchSource::Weather,
                    "New York,US: WEATHER_API_KEY is missing or invalid"
                ),
                (FetchSource::Stocks, "TIINGO_API_KEY is missing or invalid"),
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
            write_db(&db, |_| Err::<(), _>("disk full")).await,
            Err("disk full".to_string())
        );
        let panicked = write_db(&db, |_| -> Result<(), String> { panic!("bug") }).await;
        assert!(panicked.is_err());
    }
}
