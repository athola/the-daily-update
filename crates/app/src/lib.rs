//! Application state and main event loop

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

use api::company_mapping::extract_symbols;
use api::stocks::StocksClient;
use chrono::{Duration, NaiveDate};
use config::settings::{default_watchlist, Config};
use data::db::Database;
use data::models::{AvailableStock, NewsItem, StockData, WeatherData, WeatherSource};
use fetch::background::{BackgroundFetcher, FetchSource, FetchUpdate};

const MAX_NEWS_ITEMS: usize = 10;
const FETCH_CHANNEL_CAPACITY: usize = 32;
/// 6 days back from today = 7 total days including today
const MAX_DATE_HISTORY_DAYS: i64 = 6;

/// Application state
pub struct App {
    /// Whether the app should keep running
    running: bool,
    /// Current configuration
    pub config: Config,
    /// Database connection
    db: Arc<Mutex<Database>>,
    /// Current news items
    pub news: Vec<NewsItem>,
    /// Current weather data
    pub weather: Option<WeatherData>,
    /// Source of current weather data (default location or news context)
    pub weather_source: WeatherSource,
    /// Current stock data (from watchlist)
    pub stocks: Vec<StockData>,
    /// User's watchlist symbols
    pub watchlist: Vec<String>,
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
        let db = Arc::new(Mutex::new(db));

        // Load initial data from database
        // Note: lock() can fail if the mutex is poisoned (another thread panicked)
        // We recover gracefully by using defaults if this happens
        let (news, weather, stocks, watchlist) = match db.lock() {
            Ok(db) => {
                let news = db.get_news(MAX_NEWS_ITEMS).unwrap_or_default();
                let weather = db
                    .get_weather(&config.general.default_location)
                    .ok()
                    .flatten();
                let watchlist = db.get_watchlist().unwrap_or_default();
                let stocks = db.get_watchlist_stocks().unwrap_or_default();
                (news, weather, stocks, watchlist)
            }
            Err(_) => {
                // Mutex poisoned - use defaults
                eprintln!("Warning: Database mutex poisoned, using default data");
                (Vec::new(), None, Vec::new(), Vec::new())
            }
        };

        // Initialize watchlist with configured defaults if empty
        let watchlist = if watchlist.is_empty() {
            let defaults = if config.general.default_watchlist.is_empty() {
                default_watchlist()
            } else {
                config.general.default_watchlist.clone()
            };
            if let Ok(db) = db.lock() {
                for symbol in &defaults {
                    if let Err(e) = db.add_to_watchlist(symbol) {
                        eprintln!("Warning: failed to add {} to watchlist: {}", symbol, e);
                    }
                }
            }
            defaults
        } else {
            watchlist
        };

        let fetcher = Arc::new(BackgroundFetcher::new(config.clone()));

        Self {
            running: true,
            config,
            db,
            news,
            weather,
            weather_source: WeatherSource::Default,
            stocks,
            watchlist,
            news_selected: 0,
            active_panel: Panel::News,
            weather_expanded: false,
            stock_browser_open: false,
            help_open: false,
            stock_browser: StockBrowserState::new(&[]),
            fetching: false,
            errors: PanelErrors::default(),
            fetch_rx: None,
            fetch_handle: None,
            fetcher,
            pending_symbols: Vec::new(),
            selected_date: None,
        }
    }

    /// Start background fetch
    pub fn start_fetch(&mut self) {
        // Abort any in-flight fetch task
        if let Some(handle) = self.fetch_handle.take() {
            handle.abort();
        }

        self.fetching = true;
        self.errors = PanelErrors::default();
        // The full fetch below covers the whole watchlist
        self.pending_symbols.clear();

        let (tx, rx) = mpsc::channel(FETCH_CHANNEL_CAPACITY);
        self.fetch_rx = Some(rx);

        let fetcher = Arc::clone(&self.fetcher);
        let db = Arc::clone(&self.db);
        let watchlist = self.watchlist.clone();
        let from_date = self.selected_date;

        self.fetch_handle = Some(tokio::spawn(async move {
            fetcher.fetch_all(db, watchlist, from_date, tx).await;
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
        let mut should_complete = false;
        let mut news_updated = false;

        if let Some(rx) = &mut self.fetch_rx {
            while let Ok(update) = rx.try_recv() {
                match update {
                    FetchUpdate::NewsUpdated(items) => {
                        self.news = items;
                        self.news_selected =
                            self.news_selected.min(self.news.len().saturating_sub(1));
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
                    }
                    FetchUpdate::StocksAdded(new_stocks) => {
                        for stock in new_stocks {
                            if let Some(existing) =
                                self.stocks.iter_mut().find(|s| s.symbol == stock.symbol)
                            {
                                *existing = stock;
                            } else {
                                self.stocks.push(stock);
                            }
                        }
                        self.errors.stocks = None;
                    }
                    FetchUpdate::Error(source, message) => match source {
                        FetchSource::News => self.errors.news = Some(message),
                        FetchSource::Weather => self.errors.weather = Some(message),
                        FetchSource::Stocks => self.errors.stocks = Some(message),
                    },
                    FetchUpdate::Complete => {
                        should_complete = true;
                    }
                }
            }
        }

        if news_updated {
            let new_symbols = self.auto_populate_watchlist();
            self.pending_symbols.extend(new_symbols);
        }

        // Newly mentioned stocks wait for the current fetch to complete: starting
        // sooner would cancel its weather and stock updates.
        if should_complete {
            self.fetching = false;
            self.fetch_rx = None;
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
        self.stock_browser = StockBrowserState::new(&self.watchlist);
        self.stock_browser_open = true;
    }

    /// Close stock browser without saving
    pub fn close_stock_browser(&mut self) {
        self.stock_browser_open = false;
    }

    /// Save stock browser selections and close
    pub fn save_stock_browser(&mut self) {
        // Update watchlist based on selections
        let new_watchlist: Vec<String> = self
            .stock_browser
            .available
            .iter()
            .filter(|s| s.in_watchlist)
            .map(|s| s.symbol.clone())
            .collect();

        // Update database
        if let Ok(db) = self.db.lock() {
            // Remove all current items
            for symbol in &self.watchlist {
                if let Err(e) = db.remove_from_watchlist(symbol) {
                    self.errors.stocks = Some(format!("Failed to update watchlist: {}", e));
                    return;
                }
            }
            // Add new selections
            for symbol in &new_watchlist {
                if let Err(e) = db.add_to_watchlist(symbol) {
                    self.errors.stocks = Some(format!("Failed to update watchlist: {}", e));
                    return;
                }
            }
        } else {
            self.errors.stocks = Some("Database unavailable".to_string());
            return;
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

    /// Get the effective date for news filtering (today if None)
    pub fn effective_date(&self) -> NaiveDate {
        self.selected_date
            .unwrap_or_else(|| chrono::Utc::now().date_naive())
    }

    /// Navigate to previous day (up to `MAX_DATE_HISTORY_DAYS` back)
    pub fn date_prev(&mut self) {
        let today = chrono::Utc::now().date_naive();
        let min_date = today - Duration::days(MAX_DATE_HISTORY_DAYS);
        let current = self.effective_date();
        let new_date = current - Duration::days(1);

        if new_date >= min_date {
            self.selected_date = Some(new_date);
            self.start_fetch();
        }
    }

    /// Navigate to next day (up to today)
    pub fn date_next(&mut self) {
        let today = chrono::Utc::now().date_naive();
        let current = self.effective_date();
        let new_date = current + Duration::days(1);

        if new_date <= today {
            self.selected_date = if new_date == today {
                None
            } else {
                Some(new_date)
            };
            self.start_fetch();
        }
    }

    /// Reset to today's date
    pub fn date_today(&mut self) {
        if self.selected_date.is_some() {
            self.selected_date = None;
            self.start_fetch();
        }
    }

    /// Auto-add mentioned stocks to watchlist
    /// Adds any stock mentioned in headlines that isn't already in watchlist
    pub fn auto_populate_watchlist(&mut self) -> Vec<String> {
        let mentioned: HashSet<String> = self
            .news
            .iter()
            .flat_map(|news| extract_symbols(&news.headline))
            .collect();

        // Add any mentioned stock not already in watchlist
        let to_add: Vec<String> = mentioned
            .into_iter()
            .filter(|symbol| !self.watchlist.contains(symbol))
            .collect();

        if !to_add.is_empty() {
            if let Ok(db) = self.db.lock() {
                for symbol in &to_add {
                    if let Err(e) = db.add_to_watchlist(symbol) {
                        eprintln!("Warning: failed to add {} to watchlist: {}", symbol, e);
                    }
                }
            }
            self.watchlist.extend(to_add.clone());
        }

        to_add
    }
}

impl StockBrowserState {
    pub fn new(watchlist: &[String]) -> Self {
        let available = StocksClient::available_stocks()
            .into_iter()
            .map(|(symbol, name)| {
                let in_watchlist = watchlist.contains(&symbol);
                AvailableStock {
                    symbol,
                    name,
                    in_watchlist,
                }
            })
            .collect();

        Self {
            available,
            selected: 0,
            filter: String::new(),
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

    // === Date navigation ===

    #[tokio::test]
    async fn date_prev_stops_at_history_limit() {
        let mut app = make_test_app();
        let today = chrono::Utc::now().date_naive();
        assert_eq!(app.effective_date(), today);

        app.date_prev();
        assert_eq!(app.selected_date, Some(today - Duration::days(1)));

        for _ in 0..10 {
            app.date_prev();
        }
        assert_eq!(
            app.selected_date,
            Some(today - Duration::days(MAX_DATE_HISTORY_DAYS))
        );
    }

    #[tokio::test]
    async fn date_next_returns_to_today_and_stops() {
        let mut app = make_test_app();
        app.date_prev();
        app.date_next();
        assert_eq!(app.selected_date, None);

        app.date_next();
        assert_eq!(app.selected_date, None);
    }

    #[tokio::test]
    async fn date_today_clears_selection() {
        let mut app = make_test_app();
        app.date_prev();
        app.date_prev();
        app.date_today();
        assert_eq!(app.selected_date, None);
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

    // === Watchlist ===

    #[test]
    fn mentioned_companies_join_the_watchlist_once() {
        let mut app = make_test_app();
        app.news = news(&[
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
