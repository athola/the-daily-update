//! Application state

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::mpsc::{self, error::TryRecvError};

use api::company_mapping::extract_symbols;
use api::stocks::StocksClient;
use chrono::{DateTime, Days, Local, NaiveDate, NaiveTime, TimeZone, Utc};
use config::settings::{default_watchlist, Config};
use data::db::Database;
use data::models::{AvailableStock, NewsItem, StockData, WeatherData, WeatherSource};
use fetch::background::{weather_target, BackgroundFetcher, FetchSource, FetchUpdate};

const MAX_NEWS_ITEMS: usize = 10;
const FETCH_CHANNEL_CAPACITY: usize = 32;
/// 6 days back from today = 7 total days including today
const MAX_DATE_HISTORY_DAYS: u64 = 6;
/// The API returns 10 headlines at a time, but a past day collects them from many fetches
const MAX_PAST_NEWS_ITEMS: usize = 50;

/// Application state
pub struct App {
    /// Whether the app should keep running
    running: bool,
    /// Current configuration
    pub config: Config,
    /// Database connection
    db: Arc<Mutex<Database>>,
    /// News items shown: the latest headlines, or those of `selected_date`
    pub news: Vec<NewsItem>,
    /// Latest headlines, kept while a past day is shown
    latest_news: Vec<NewsItem>,
    /// Current weather data
    pub weather: Option<WeatherData>,
    /// Source of current weather data (default location or news context)
    pub weather_source: WeatherSource,
    /// Current stock data (from watchlist)
    pub stocks: Vec<StockData>,
    /// User's watchlist symbols
    pub watchlist: Vec<String>,
    /// Symbols the user removed, which headlines must not add back
    dismissed: Vec<String>,
    /// Selected news index
    pub news_selected: usize,
    /// Currently active panel
    pub active_panel: Panel,
    /// Whether weather widget is expanded
    pub weather_expanded: bool,
    /// Whether stock browser modal is open
    pub stock_browser_open: bool,
    /// Whether help overlay is open
    pub help_open: bool,
    /// Stock browser state
    pub stock_browser: StockBrowserState,
    /// Whether data is currently being fetched
    pub fetching: bool,
    /// Current error messages per panel
    pub errors: PanelErrors,
    /// Channel receiver for fetch updates
    fetch_rx: Option<mpsc::Receiver<FetchUpdate>>,
    /// Handle to current background fetch task
    fetch_handle: Option<tokio::task::JoinHandle<()>>,
    /// Shared across fetches so API clients keep their connections and name cache
    fetcher: Arc<BackgroundFetcher>,
    /// Symbols to fetch once the current fetch completes
    pending_symbols: Vec<String>,
    /// Selected date for news filtering (None = today)
    pub selected_date: Option<NaiveDate>,
}

/// Which panel is currently active
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    News,
    Stocks,
}

/// Stock browser modal state
#[derive(Debug, Clone)]
pub struct StockBrowserState {
    pub available: Vec<AvailableStock>,
    pub selected: usize,
    pub filter: String,
    /// Why the last save failed
    pub error: Option<String>,
}

/// Error messages per panel
#[derive(Debug, Clone, Default)]
pub struct PanelErrors {
    pub news: Option<String>,
    pub weather: Option<String>,
    pub stocks: Option<String>,
}

impl App {
    /// Create a new application with the given config and database
    pub fn new(config: Config, db: Database) -> Self {
        let news = db.get_latest_news(MAX_NEWS_ITEMS).unwrap_or_default();
        let (weather, weather_source) = cached_weather(&db, &news, &config);
        let dismissed = db.get_dismissed_symbols().unwrap_or_default();

        let mut errors = PanelErrors::default();
        let watchlist = match db.get_watchlist() {
            // Never set up. A list the user emptied has dismissed symbols instead.
            Ok(symbols) if symbols.is_empty() && dismissed.is_empty() => {
                let defaults = configured_watchlist(&config);
                if let Err(e) = db.set_watchlist(&defaults) {
                    errors.stocks = Some(format!("Watchlist not saved: {}", e));
                }
                defaults
            }
            Ok(symbols) => symbols,
            // Show the defaults, but leave the stored list alone
            Err(e) => {
                errors.stocks = Some(format!("Watchlist not loaded: {}", e));
                configured_watchlist(&config)
            }
        };
        let stocks = db.get_watchlist_stocks().unwrap_or_default();

        let fetcher = Arc::new(BackgroundFetcher::new(&config, &stocks));

        Self {
            running: true,
            config,
            db: Arc::new(Mutex::new(db)),
            latest_news: news.clone(),
            news,
            weather,
            weather_source,
            stocks,
            watchlist,
            dismissed,
            news_selected: 0,
            active_panel: Panel::News,
            weather_expanded: false,
            stock_browser_open: false,
            help_open: false,
            stock_browser: StockBrowserState::new(&[], &[]),
            fetching: false,
            errors,
            fetch_rx: None,
            fetch_handle: None,
            fetcher,
            pending_symbols: Vec::new(),
            selected_date: None,
        }
    }

    fn db(&self) -> MutexGuard<'_, Database> {
        // Writes are transactions, so a panic elsewhere leaves the data intact
        self.db.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Refresh, unless a refresh is already running. Holding the key down must not
    /// use up the APIs' daily request limits.
    pub fn refresh(&mut self) {
        if !self.fetching {
            self.start_fetch();
        }
    }

    /// Start background fetch, replacing any fetch in progress
    pub fn start_fetch(&mut self) {
        // Abort any in-flight fetch task
        if let Some(handle) = self.fetch_handle.take() {
            handle.abort();
        }

        self.fetching = true;
        // The full fetch below covers the whole watchlist
        self.pending_symbols.clear();

        let (tx, rx) = mpsc::channel(FETCH_CHANNEL_CAPACITY);
        self.fetch_rx = Some(rx);

        let fetcher = Arc::clone(&self.fetcher);
        let db = Arc::clone(&self.db);
        let watchlist = self.watchlist.clone();

        self.fetch_handle = Some(tokio::spawn(async move {
            fetcher.fetch_all(db, watchlist, tx).await;
        }));
    }

    /// Fetch stock data for additional symbols (non-blocking).
    /// Replaces the fetch channel, so call only when no fetch is running.
    fn fetch_additional_stocks(&mut self, symbols: Vec<String>) {
        self.fetching = true;

        let fetcher = Arc::clone(&self.fetcher);
        let db = Arc::clone(&self.db);

        // Create new channel for stock updates
        let (tx, rx) = mpsc::channel(FETCH_CHANNEL_CAPACITY);
        self.fetch_rx = Some(rx);

        self.fetch_handle = Some(tokio::spawn(async move {
            fetcher.fetch_stocks_only(symbols, db, tx).await;
        }));
    }

    /// Process any pending fetch updates
    pub fn process_fetch_updates(&mut self) {
        let mut completed = false;
        let mut news_updated = false;
        let mut stocks_updated = false;

        while let Some(rx) = &mut self.fetch_rx {
            let update = match rx.try_recv() {
                Ok(update) => update,
                Err(TryRecvError::Empty) => break,
                // The task ended without completing, so nothing more will arrive
                Err(TryRecvError::Disconnected) => FetchUpdate::Complete,
            };
            match update {
                FetchUpdate::NewsUpdated(items) => {
                    self.latest_news = items;
                    self.errors.news = None;
                    news_updated = true;
                }
                FetchUpdate::WeatherUpdated(data, source) => {
                    self.weather = Some(data);
                    self.weather_source = source;
                    self.errors.weather = None;
                }
                FetchUpdate::StocksUpdated(stocks) => {
                    self.stocks = stocks;
                    self.errors.stocks = None;
                    stocks_updated = true;
                }
                FetchUpdate::StocksAdded(new_stocks) => {
                    for stock in new_stocks {
                        self.stocks.retain(|s| s.symbol != stock.symbol);
                        self.stocks.push(stock);
                    }
                    // Other stocks may still be out of date, so an error stays
                    stocks_updated = true;
                }
                FetchUpdate::Error(source, message) => match source {
                    FetchSource::News => self.errors.news = Some(message),
                    FetchSource::Weather => self.errors.weather = Some(message),
                    FetchSource::Stocks => self.errors.stocks = Some(message),
                },
                FetchUpdate::Complete => {
                    completed = true;
                    self.fetch_rx = None;
                }
            }
        }

        if stocks_updated {
            // The API answers in its own order
            let position = |s: &StockData| self.watchlist.iter().position(|w| *w == s.symbol);
            self.stocks
                .sort_by_key(|s| position(s).unwrap_or(usize::MAX));
        }

        if news_updated {
            if self.selected_date.is_none() {
                self.news = self.latest_news.clone();
                self.news_selected = self.news_selected.min(self.news.len().saturating_sub(1));
            }
            let new_symbols = self.auto_populate_watchlist();
            self.pending_symbols.extend(new_symbols);
        }

        // Newly mentioned stocks wait for the current fetch to complete: starting
        // sooner would cancel its weather and stock updates.
        if completed {
            self.fetching = false;
            self.fetch_handle = None;

            let symbols = std::mem::take(&mut self.pending_symbols);
            if !symbols.is_empty() {
                self.fetch_additional_stocks(symbols);
            }
        }
    }

    /// Check if the application is still running
    pub fn is_running(&self) -> bool {
        self.running
    }

    /// Handle quit action
    pub fn quit(&mut self) {
        self.running = false;
    }

    /// Toggle weather widget expansion
    pub fn toggle_weather(&mut self) {
        self.weather_expanded = !self.weather_expanded;
    }

    /// Toggle help overlay visibility
    pub fn toggle_help(&mut self) {
        self.help_open = !self.help_open;
    }

    /// Close help overlay
    pub fn close_help(&mut self) {
        self.help_open = false;
    }

    /// Open stock browser modal
    pub fn open_stock_browser(&mut self) {
        self.stock_browser = StockBrowserState::new(&self.watchlist, &self.dismissed);
        self.stock_browser_open = true;
    }

    /// Close stock browser without saving
    pub fn close_stock_browser(&mut self) {
        self.stock_browser_open = false;
    }

    /// Save stock browser selections and close
    pub fn save_stock_browser(&mut self) {
        // The browser lists the current watchlist first, in order, so this keeps its order
        let new_watchlist: Vec<String> = self
            .stock_browser
            .available
            .iter()
            .filter(|s| s.in_watchlist)
            .map(|s| s.symbol.clone())
            .collect();

        let saved = {
            let db = self.db();
            db.set_watchlist(&new_watchlist)
                .and_then(|()| db.get_dismissed_symbols())
        };
        match saved {
            Ok(dismissed) => self.dismissed = dismissed,
            Err(e) => {
                self.stock_browser.error = Some(format!("Not saved: {}", e));
                return;
            }
        }

        self.watchlist = new_watchlist;
        self.stock_browser_open = false;

        // Trigger refresh to get new stock data
        self.start_fetch();
    }

    /// Navigate news selection
    pub fn news_next(&mut self) {
        if !self.news.is_empty() {
            self.news_selected = (self.news_selected + 1) % self.news.len();
        }
    }

    pub fn news_prev(&mut self) {
        if !self.news.is_empty() {
            self.news_selected = self
                .news_selected
                .checked_sub(1)
                .unwrap_or(self.news.len() - 1);
        }
    }

    /// Navigate stock browser
    pub fn stock_browser_next(&mut self) {
        let filtered_len = self.stock_browser.filtered_stocks().len();
        if filtered_len > 0 {
            self.stock_browser.selected = (self.stock_browser.selected + 1) % filtered_len;
        }
    }

    pub fn stock_browser_prev(&mut self) {
        let filtered_len = self.stock_browser.filtered_stocks().len();
        if filtered_len > 0 {
            self.stock_browser.selected = self
                .stock_browser
                .selected
                .checked_sub(1)
                .unwrap_or(filtered_len - 1);
        }
    }

    /// Type a character into the stock browser filter
    pub fn stock_browser_type(&mut self, c: char) {
        self.stock_browser.filter.push(c);
        self.stock_browser.selected = 0;
    }

    /// Delete the last character from the stock browser filter
    pub fn stock_browser_backspace(&mut self) {
        self.stock_browser.filter.pop();
        self.stock_browser.selected = 0;
    }

    /// Toggle selected stock in browser
    pub fn stock_browser_toggle(&mut self) {
        let filtered: Vec<_> = self.stock_browser.filtered_stocks();
        if let Some(symbol) = filtered
            .get(self.stock_browser.selected)
            .map(|s| s.symbol.clone())
        {
            if let Some(stock) = self
                .stock_browser
                .available
                .iter_mut()
                .find(|s| s.symbol == symbol)
            {
                stock.in_watchlist = !stock.in_watchlist;
            }
        }
    }

    /// Switch active panel
    pub fn next_panel(&mut self) {
        self.active_panel = match self.active_panel {
            Panel::News => Panel::Stocks,
            Panel::Stocks => Panel::News,
        };
    }

    /// Get the date whose news is shown (today if None)
    pub fn effective_date(&self) -> NaiveDate {
        self.selected_date.unwrap_or_else(today)
    }

    /// Show the previous day's stored news (up to `MAX_DATE_HISTORY_DAYS` back)
    pub fn date_prev(&mut self) {
        let date = self.effective_date() - Days::new(1);
        if date >= today() - Days::new(MAX_DATE_HISTORY_DAYS) {
            self.show_date(date);
        }
    }

    /// Show the next day's news (up to today)
    pub fn date_next(&mut self) {
        if self.selected_date.is_some() {
            self.show_date(self.effective_date() + Days::new(1));
        }
    }

    /// Return to today's news
    pub fn date_today(&mut self) {
        if self.selected_date.is_some() {
            self.show_date(today());
        }
    }

    /// Show the news for a date: the latest headlines for today, stored ones for the past
    fn show_date(&mut self, date: NaiveDate) {
        self.news_selected = 0;
        if date >= today() {
            self.selected_date = None;
            self.news = self.latest_news.clone();
            return;
        }

        self.selected_date = Some(date);
        let stored = self.db().get_news_between(
            start_of_day(date, &Local),
            start_of_day(date + Days::new(1), &Local),
            MAX_PAST_NEWS_ITEMS,
        );
        match stored {
            Ok(news) => self.news = news,
            Err(e) => {
                self.news = Vec::new();
                self.errors.news = Some(format!("News not loaded: {}", e));
            }
        }
    }

    /// Add stocks mentioned in the latest headlines to the watchlist, except those the
    /// user removed. Returns the added symbols.
    pub fn auto_populate_watchlist(&mut self) -> Vec<String> {
        let mentioned: Vec<String> = self
            .latest_news
            .iter()
            .flat_map(|news| extract_symbols(&news.headline))
            .collect();
        let mut added = Vec::new();
        for symbol in mentioned {
            if self.watchlist.contains(&symbol)
                || self.dismissed.contains(&symbol)
                || added.contains(&symbol)
            {
                continue;
            }
            let saved = self.db().add_to_watchlist(&symbol);
            if let Err(e) = saved {
                self.errors.stocks = Some(format!("{} not added to watchlist: {}", symbol, e));
                break;
            }
            // An open browser would otherwise remove the symbol again on save
            self.stock_browser.select(&symbol);
            added.push(symbol);
        }

        self.watchlist.extend(added.iter().cloned());
        added
    }
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// The moment a date begins in a time zone
fn start_of_day(date: NaiveDate, zone: &impl TimeZone) -> DateTime<Utc> {
    let midnight = date.and_time(NaiveTime::MIN);
    // Where a clock change skips midnight, UTC midnight is close enough
    zone.from_local_datetime(&midnight)
        .earliest()
        .map_or_else(|| midnight.and_utc(), |start| start.to_utc())
}

/// Watchlist for a first run: the configured one, else the built-in one
fn configured_watchlist(config: &Config) -> Vec<String> {
    let mut symbols: Vec<String> = Vec::new();
    for symbol in &config.general.default_watchlist {
        let symbol = symbol.trim().to_uppercase();
        if !symbol.is_empty() && !symbols.contains(&symbol) {
            symbols.push(symbol);
        }
    }
    if symbols.is_empty() {
        default_watchlist()
    } else {
        symbols
    }
}

/// Load the weather the last fetch stored: for the lead story, else the default location
fn cached_weather(
    db: &Database,
    news: &[NewsItem],
    config: &Config,
) -> (Option<WeatherData>, WeatherSource) {
    let default = config.general.default_location.as_str();
    [
        weather_target(news, default),
        (default, WeatherSource::Default),
    ]
    .into_iter()
    .find_map(|(location, source)| {
        let weather = db.get_weather(location).ok().flatten()?;
        Some((Some(weather), source))
    })
    .unwrap_or_default()
}

impl StockBrowserState {
    /// List the watchlist first, then the built-in stocks and anything removed earlier
    pub fn new(watchlist: &[String], dismissed: &[String]) -> Self {
        let known = StocksClient::available_stocks();
        let mut available: Vec<AvailableStock> = Vec::new();

        let symbols = watchlist
            .iter()
            .chain(known.iter().map(|(symbol, _)| symbol))
            .chain(dismissed);
        for symbol in symbols {
            if available.iter().any(|s| s.symbol == *symbol) {
                continue;
            }
            let name = known.iter().find(|(s, _)| s == symbol);
            available.push(AvailableStock {
                symbol: symbol.clone(),
                name: name.map(|(_, name)| name.clone()).unwrap_or_default(),
                in_watchlist: watchlist.contains(symbol),
            });
        }

        Self {
            available,
            selected: 0,
            filter: String::new(),
            error: None,
        }
    }

    /// Tick a symbol, listing it first if needed
    fn select(&mut self, symbol: &str) {
        match self.available.iter_mut().find(|s| s.symbol == symbol) {
            Some(stock) => stock.in_watchlist = true,
            None => self.available.push(AvailableStock {
                symbol: symbol.to_string(),
                name: String::new(),
                in_watchlist: true,
            }),
        }
    }

    pub fn filtered_stocks(&self) -> Vec<&AvailableStock> {
        if self.filter.is_empty() {
            return self.available.iter().collect();
        }
        let filter_lower = self.filter.to_lowercase();
        self.available
            .iter()
            .filter(|s| {
                s.symbol.to_lowercase().contains(&filter_lower)
                    || s.name.to_lowercase().contains(&filter_lower)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use data::test_helpers::{
        create_test_news_item, create_test_stock_data, create_test_weather_data,
    };

    fn app_with_db(db: Database) -> App {
        App::new(Config::default(), db)
    }

    /// The default config has no API keys, so fetches started here build no
    /// clients and make no network requests.
    fn make_test_app() -> App {
        app_with_db(Database::in_memory().unwrap())
    }

    fn news(headlines: &[&str]) -> Vec<NewsItem> {
        headlines.iter().map(|h| create_test_news_item(h)).collect()
    }

    /// Deliver updates the way a background fetch would
    fn deliver(app: &mut App, updates: Vec<FetchUpdate>) {
        let (tx, rx) = mpsc::channel(updates.len());
        for update in updates {
            tx.try_send(update).unwrap();
        }
        app.fetch_rx = Some(rx);
        app.process_fetch_updates();
    }

    // === Startup ===

    #[test]
    fn new_app_loads_cached_data() {
        let db = Database::in_memory().unwrap();
        db.insert_news(&create_test_news_item("Cached")).unwrap();
        db.add_to_watchlist("AAPL").unwrap();
        db.upsert_stock(&create_test_stock_data("AAPL")).unwrap();

        let app = app_with_db(db);

        assert!(app.is_running());
        assert_eq!(app.news[0].headline, "Cached");
        assert_eq!(app.watchlist, ["AAPL"]);
        assert_eq!(app.stocks[0].symbol, "AAPL");
    }

    #[test]
    fn empty_watchlist_is_seeded_from_config_then_builtin_defaults() {
        for (configured, expected) in [
            (vec!["AAPL", "MSFT"], vec!["AAPL", "MSFT"]),
            (vec![], vec!["SPY", "QQQ", "DIA"]),
        ] {
            let mut config = Config::default();
            config.general.default_watchlist = configured.into_iter().map(String::from).collect();
            let app = App::new(config, Database::in_memory().unwrap());

            assert_eq!(app.watchlist, expected);
            assert_eq!(app.db.lock().unwrap().get_watchlist().unwrap(), expected);
        }
    }

    #[test]
    fn configured_symbols_are_normalized() {
        let mut config = Config::default();
        config.general.default_watchlist = ["aapl", " MSFT ", "", "AAPL"].map(String::from).into();
        let app = App::new(config, Database::in_memory().unwrap());
        assert_eq!(app.watchlist, ["AAPL", "MSFT"]);
    }

    #[test]
    fn cached_weather_is_found_by_lead_story_then_default_location() {
        let lead = NewsItem {
            location: Some("Boston, MA".to_string()),
            ..create_test_news_item("Lead")
        };
        for (cached, expected_source) in [
            (
                vec!["New York,US", "Boston, MA"],
                WeatherSource::NewsContext,
            ),
            (vec!["New York,US"], WeatherSource::Default),
        ] {
            let db = Database::in_memory().unwrap();
            db.store_news(std::slice::from_ref(&lead)).unwrap();
            for location in &cached {
                db.upsert_weather(&create_test_weather_data(location))
                    .unwrap();
            }
            let app = app_with_db(db);
            assert_eq!(app.weather.unwrap().location, cached[cached.len() - 1]);
            assert_eq!(app.weather_source, expected_source);
        }
    }

    // === Date navigation ===

    #[test]
    fn date_navigation_stays_within_the_week() {
        let mut app = make_test_app();
        assert_eq!(app.effective_date(), today());
        app.date_next();
        assert_eq!(app.selected_date, None);

        for _ in 0..10 {
            app.date_prev();
        }
        assert_eq!(
            app.selected_date,
            Some(today() - Days::new(MAX_DATE_HISTORY_DAYS))
        );

        app.date_today();
        assert_eq!(app.selected_date, None);

        app.date_prev();
        app.date_next();
        assert_eq!(app.selected_date, None);
    }

    #[test]
    fn days_begin_at_midnight_in_the_given_zone() {
        let date = NaiveDate::from_ymd_opt(2026, 1, 15).unwrap();
        for (offset_hours, expected) in [
            (-6, "2026-01-15T06:00:00+00:00"),
            (0, "2026-01-15T00:00:00+00:00"),
            (9, "2026-01-14T15:00:00+00:00"),
        ] {
            let zone = chrono::FixedOffset::east_opt(offset_hours * 3600).unwrap();
            assert_eq!(start_of_day(date, &zone).to_rfc3339(), expected);
        }
    }

    #[test]
    fn past_days_show_stored_news_without_fetching() {
        let db = Database::in_memory().unwrap();
        let yesterday = NewsItem {
            published_at: start_of_day(today(), &Local) - chrono::Duration::hours(1),
            url: None,
            ..create_test_news_item("Yesterday")
        };
        db.store_news(&[yesterday]).unwrap();
        db.store_news(&news(&["Today"])).unwrap();
        let mut app = app_with_db(db);
        assert_eq!(app.news[0].headline, "Today");

        app.date_prev();
        assert_eq!(app.news.len(), 1);
        assert_eq!(app.news[0].headline, "Yesterday");
        assert!(!app.fetching);

        // A refresh that finishes meanwhile does not replace the day on screen
        deliver(&mut app, vec![FetchUpdate::NewsUpdated(news(&["Fresh"]))]);
        assert_eq!(app.news[0].headline, "Yesterday");
        app.date_today();
        assert_eq!(app.news[0].headline, "Fresh");

        app.date_prev();
        app.date_prev();
        assert!(app.news.is_empty());
    }

    // === News ===

    #[test]
    fn news_navigation_wraps() {
        let mut app = make_test_app();
        app.news = news(&["a", "b", "c"]);

        app.news_prev();
        assert_eq!(app.news_selected, 2);
        app.news_next();
        assert_eq!(app.news_selected, 0);
    }

    #[test]
    fn news_navigation_is_safe_when_empty() {
        let mut app = make_test_app();
        app.news_next();
        app.news_prev();
        assert_eq!(app.news_selected, 0);
    }

    #[test]
    fn news_update_clamps_selection() {
        let mut app = make_test_app();
        app.news_selected = 9;
        deliver(&mut app, vec![FetchUpdate::NewsUpdated(news(&["a", "b"]))]);
        assert_eq!(app.news_selected, 1);

        deliver(&mut app, vec![FetchUpdate::NewsUpdated(Vec::new())]);
        assert_eq!(app.news_selected, 0);
    }

    // === Fetch updates ===

    #[test]
    fn stocks_added_merges_and_stocks_updated_replaces() {
        let mut app = make_test_app();
        app.stocks = vec![create_test_stock_data("SPY"), create_test_stock_data("QQQ")];
        let repriced = StockData {
            price: Some(1.0),
            ..create_test_stock_data("SPY")
        };

        deliver(
            &mut app,
            vec![FetchUpdate::StocksAdded(vec![
                repriced,
                create_test_stock_data("TSLA"),
            ])],
        );
        let symbols: Vec<_> = app.stocks.iter().map(|s| s.symbol.as_str()).collect();
        assert_eq!(symbols, ["SPY", "QQQ", "TSLA"]);
        assert_eq!(app.stocks[0].price, Some(1.0));

        deliver(
            &mut app,
            vec![FetchUpdate::StocksUpdated(vec![create_test_stock_data(
                "DIA",
            )])],
        );
        assert_eq!(app.stocks.len(), 1);
    }

    #[test]
    fn errors_go_to_their_panel_and_complete_ends_fetching() {
        let mut app = make_test_app();
        app.fetching = true;
        deliver(
            &mut app,
            vec![
                FetchUpdate::Error(FetchSource::News, "n".to_string()),
                FetchUpdate::Error(FetchSource::Weather, "w".to_string()),
                FetchUpdate::Error(FetchSource::Stocks, "s".to_string()),
                FetchUpdate::Complete,
            ],
        );
        assert_eq!(app.errors.news.as_deref(), Some("n"));
        assert_eq!(app.errors.weather.as_deref(), Some("w"));
        assert_eq!(app.errors.stocks.as_deref(), Some("s"));
        assert!(!app.fetching);
    }

    #[tokio::test]
    async fn new_mentions_do_not_interrupt_the_running_fetch() {
        let mut app = make_test_app();
        let (tx, rx) = mpsc::channel(FETCH_CHANNEL_CAPACITY);
        app.fetching = true;
        app.fetch_rx = Some(rx);
        app.fetch_handle = Some(tokio::spawn(std::future::pending()));

        // News lands first and mentions a company outside the watchlist
        let _ = tx.try_send(FetchUpdate::NewsUpdated(news(&["Tesla opens factory"])));
        app.process_fetch_updates();
        assert!(app.watchlist.contains(&"TSLA".to_string()));

        // The rest of the same fetch arrives on a later tick
        let _ = tx.try_send(FetchUpdate::WeatherUpdated(
            create_test_weather_data("Boston"),
            WeatherSource::Default,
        ));
        let _ = tx.try_send(FetchUpdate::StocksUpdated(vec![create_test_stock_data(
            "SPY",
        )]));
        let _ = tx.try_send(FetchUpdate::Complete);
        app.process_fetch_updates();

        assert_eq!(app.weather.as_ref().unwrap().location, "Boston");
        assert_eq!(app.stocks[0].symbol, "SPY");

        // Only then does the follow-up for the new symbol run, to completion
        assert!(app.fetching);
        let follow_up = app.fetch_handle.take().expect("follow-up fetch started");
        follow_up.await.unwrap();
        app.process_fetch_updates();
        assert!(!app.fetching);
        assert!(app.fetch_rx.is_none());
    }

    #[test]
    fn adding_a_stock_does_not_hide_a_failed_stock_refresh() {
        let mut app = make_test_app();
        deliver(
            &mut app,
            vec![
                FetchUpdate::Error(FetchSource::Stocks, "HTTP 500".to_string()),
                FetchUpdate::StocksAdded(vec![create_test_stock_data("TSLA")]),
            ],
        );
        assert_eq!(app.stocks[0].symbol, "TSLA");
        assert_eq!(app.errors.stocks.as_deref(), Some("HTTP 500"));
    }

    #[test]
    fn a_fetch_that_dies_stops_the_refresh_indicator() {
        let mut app = make_test_app();
        app.fetching = true;
        deliver(&mut app, vec![FetchUpdate::NewsUpdated(news(&["a"]))]);
        assert_eq!(app.news.len(), 1);

        // The sender is gone by the next tick
        app.process_fetch_updates();
        assert!(!app.fetching);
    }

    #[tokio::test]
    async fn refresh_does_not_restart_a_running_fetch() {
        let mut app = make_test_app();
        app.fetching = true;
        app.refresh();
        assert!(app.fetch_handle.is_none());

        app.fetching = false;
        app.refresh();
        assert!(app.fetching && app.fetch_handle.is_some());
    }

    #[tokio::test]
    async fn errors_stay_visible_until_their_panel_updates() {
        let mut app = make_test_app();
        app.errors.stocks = Some("Watchlist not loaded".to_string());
        app.start_fetch();
        assert!(app.errors.stocks.is_some());
        deliver(&mut app, vec![FetchUpdate::StocksUpdated(Vec::new())]);
        assert!(app.errors.stocks.is_none());
    }

    // === Watchlist ===

    #[test]
    fn a_watchlist_that_fails_to_load_is_not_overwritten() {
        let db = Database::in_memory().unwrap();
        for symbol in ["NFLX", "TSLA"] {
            db.add_to_watchlist(symbol).unwrap();
        }
        // A symbol stored as binary cannot be read as text
        db.execute_batch("UPDATE watchlist SET symbol = x'FF' WHERE symbol = 'TSLA'")
            .unwrap();

        let app = app_with_db(db);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
        let error = app.errors.stocks.as_deref().unwrap();
        assert!(error.starts_with("Watchlist not loaded"), "{error}");

        let db = app.db.lock().unwrap();
        db.execute_batch("UPDATE watchlist SET symbol = 'TSLA' WHERE symbol = x'FF'")
            .unwrap();
        assert_eq!(db.get_watchlist().unwrap(), ["NFLX", "TSLA"]);
    }

    // Starting a fetch would panic here, because there is no async runtime
    #[test]
    fn a_failed_save_keeps_the_stock_browser_open_and_the_watchlist_unchanged() {
        let mut app = make_test_app();
        app.db
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER full BEFORE INSERT ON watchlist
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END",
            )
            .unwrap();
        app.open_stock_browser();
        app.stock_browser_toggle();
        app.save_stock_browser();

        assert!(app.stock_browser_open);
        let error = app.stock_browser.error.as_deref().unwrap();
        assert!(error.contains("disk full"), "{error}");
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
        assert_eq!(
            app.db.lock().unwrap().get_watchlist().unwrap(),
            app.watchlist
        );
        assert!(!app.fetching);
    }

    #[tokio::test]
    async fn an_emptied_watchlist_stays_empty_after_restart() {
        let mut app = make_test_app();
        app.open_stock_browser();
        for stock in &mut app.stock_browser.available {
            stock.in_watchlist = false;
        }
        app.save_stock_browser();
        assert!(app.watchlist.is_empty());

        let handle = app.fetch_handle.take().unwrap();
        handle.await.unwrap();
        let db = std::mem::replace(&mut *app.db.lock().unwrap(), Database::in_memory().unwrap());
        assert!(app_with_db(db).watchlist.is_empty());
    }

    #[tokio::test]
    async fn symbols_added_while_the_browser_is_open_survive_saving() {
        let mut app = make_test_app();
        app.open_stock_browser();
        app.latest_news = news(&["Tesla and Netflix rally"]);
        app.auto_populate_watchlist();
        app.save_stock_browser();
        for symbol in ["TSLA", "NFLX"] {
            assert!(app.watchlist.contains(&symbol.to_string()), "{symbol}");
        }
        assert!(app.dismissed.is_empty());
    }

    #[test]
    fn removed_symbols_can_be_picked_again() {
        let browser = StockBrowserState::new(&["SPY".to_string()], &["NFLX".to_string()]);
        let nflx = browser.available.iter().find(|s| s.symbol == "NFLX");
        assert!(!nflx.unwrap().in_watchlist);
    }

    #[test]
    fn mentioned_companies_join_the_watchlist_once() {
        let mut app = make_test_app();
        app.latest_news = news(&[
            "Tesla announces new factory",
            "Tesla stock surges",
            "Markets mixed today",
        ]);

        assert_eq!(app.auto_populate_watchlist(), ["TSLA"]);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA", "TSLA"]);
        assert_eq!(
            app.db.lock().unwrap().get_watchlist().unwrap(),
            app.watchlist
        );
        assert!(app.auto_populate_watchlist().is_empty());
    }

    #[tokio::test]
    async fn saving_stock_browser_persists_selection() {
        let mut app = make_test_app();
        app.open_stock_browser();
        for c in "aapl".chars() {
            app.stock_browser_type(c);
        }
        app.stock_browser_toggle();
        app.save_stock_browser();

        assert!(!app.stock_browser_open);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA", "AAPL"]);
        assert_eq!(
            app.db.lock().unwrap().get_watchlist().unwrap(),
            app.watchlist
        );
    }

    #[test]
    fn closing_stock_browser_discards_selection() {
        let mut app = make_test_app();
        app.open_stock_browser();
        app.stock_browser_toggle();
        app.close_stock_browser();

        assert!(!app.stock_browser_open);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
    }

    #[test]
    fn stock_browser_filters_by_symbol_or_name() {
        let mut app = make_test_app();
        app.open_stock_browser();
        let all = app.stock_browser.filtered_stocks().len();

        for filter in ["nvda", "nvidia"] {
            app.stock_browser.filter = filter.to_string();
            let matches = app.stock_browser.filtered_stocks();
            assert_eq!(matches.len(), 1);
            assert_eq!(matches[0].symbol, "NVDA");
        }

        app.stock_browser.filter = "x".to_string();
        app.stock_browser_backspace();
        assert_eq!(app.stock_browser.filtered_stocks().len(), all);
    }

    #[test]
    fn stock_browser_navigation_wraps() {
        let mut app = make_test_app();
        app.open_stock_browser();
        app.stock_browser_prev();
        assert_eq!(
            app.stock_browser.selected,
            app.stock_browser.available.len() - 1
        );
        app.stock_browser_next();
        assert_eq!(app.stock_browser.selected, 0);
    }

    #[tokio::test]
    async fn saving_an_unchanged_browser_keeps_unlisted_symbols_and_order() {
        let db = Database::in_memory().unwrap();
        for symbol in ["NFLX", "TSLA", "SPY"] {
            db.add_to_watchlist(symbol).unwrap();
        }
        let mut app = app_with_db(db);
        app.open_stock_browser();
        app.save_stock_browser();
        assert_eq!(app.watchlist, ["NFLX", "TSLA", "SPY"]);
    }

    #[tokio::test]
    async fn removed_symbols_are_not_added_back_by_headlines() {
        let mut app = make_test_app();
        deliver(
            &mut app,
            vec![FetchUpdate::NewsUpdated(news(&["Tesla opens factory"]))],
        );
        assert!(app.watchlist.contains(&"TSLA".to_string()));

        app.open_stock_browser();
        app.stock_browser.filter = "tsla".to_string();
        app.stock_browser_toggle();
        app.save_stock_browser();
        deliver(
            &mut app,
            vec![FetchUpdate::NewsUpdated(news(&["Tesla opens factory"]))],
        );
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
    }

    // === Simple state ===

    #[test]
    fn toggles_and_quit() {
        let mut app = make_test_app();
        app.toggle_weather();
        assert!(app.weather_expanded);
        app.toggle_weather();
        assert!(!app.weather_expanded);

        app.next_panel();
        assert_eq!(app.active_panel, Panel::Stocks);
        app.next_panel();
        assert_eq!(app.active_panel, Panel::News);

        app.quit();
        assert!(!app.is_running());
    }
}
