//! Application state

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{mpsc, oneshot};

use api::company_mapping::extract_symbols;
use api::stocks::POPULAR_STOCKS;
use config::feed::{ConnectorConfig, NEWSAPI};
use config::settings::{default_watchlist, Config};
use data::db::Database;
use data::models::{AvailableStock, NewsItem, StockData, Watchlist, WeatherData};
use fetch::background::{
    BackgroundFetcher, FetchRequest, FetchSource, FetchUpdate, SharedDatabase,
};
use jiff::{civil::Date, tz::TimeZone, SignedDuration, Timestamp};
use ranking::{rank, same_page, Profile, Ranked, View};
use tokio::task::JoinHandle;

/// Stories in the news panel
const MAX_NEWS_ITEMS: usize = 50;
const FETCH_CHANNEL_CAPACITY: usize = 32;
/// Days of news that can be browsed, including today. Older news need not be kept.
pub const NEWS_HISTORY_DAYS: u32 = 7;
/// Stories of a past day to choose from. It collects them from many fetches.
const MAX_PAST_NEWS_ITEMS: usize = 1000;

/// How often to look for what another process stored
const LOOK_INTERVAL: SignedDuration = SignedDuration::from_secs(30);

const ONE_DAY: SignedDuration = SignedDuration::from_hours(24);

/// Starts a fetch in the background
type StartFetch =
    Box<dyn Fn(FetchRequest, SharedDatabase, mpsc::Sender<FetchUpdate>) -> JoinHandle<()>>;

/// What another process can have changed
struct Stored {
    /// Connectors that answered after the last answer known here, with the time
    news_times: HashMap<String, Timestamp>,
    /// Their latest stories
    news: Vec<NewsItem>,
    weather: Option<WeatherData>,
    watchlist: Watchlist,
    stocks: Vec<StockData>,
}

pub struct App {
    running: bool,
    pub config: Config,
    db: SharedDatabase,
    /// Stories shown, in order: the latest, or those of `selected_date`
    pub news: Vec<Ranked>,
    /// The latest stories of every connector, unordered
    latest_news: Vec<NewsItem>,
    /// When each connector last answered
    news_times: HashMap<String, Timestamp>,
    /// The stories of `selected_date`, unordered
    past_news: Vec<NewsItem>,
    /// How the news is ordered
    pub view: View,
    /// The only connector to show, or all of them
    pub connector: Option<String>,
    /// The reader's interests and settings
    profile: Profile,
    pub weather: Option<WeatherData>,
    /// Weather looked up since the last refresh for cities that headlines name
    story_weather: HashMap<String, Result<WeatherData, String>>,
    /// The city being looked up, if any
    story_lookup: Option<(String, oneshot::Receiver<Result<WeatherData, String>>)>,
    /// Prices of the stocks in the watchlist
    pub stocks: Vec<StockData>,
    /// User's watchlist symbols
    pub watchlist: Vec<String>,
    /// Whether the stored watchlist was read. If not, it must not be replaced.
    watchlist_loaded: bool,
    /// Whether the watchlist holds first-run defaults that could not be stored
    defaults_unsaved: bool,
    /// Symbols the user removed, which headlines must not add back
    dismissed: Vec<String>,
    pub news_selected: usize,
    pub active_panel: Panel,
    pub weather_expanded: bool,
    pub stock_browser_open: bool,
    pub help_open: bool,
    pub stock_browser: StockBrowserState,
    pub fetching: bool,
    pub errors: PanelErrors,
    fetch_rx: Option<mpsc::Receiver<FetchUpdate>>,
    fetch_handle: Option<JoinHandle<()>>,
    /// Shared across fetches so API clients keep their connections and name cache
    fetcher: Arc<BackgroundFetcher>,
    /// Runs requests on `fetcher`; tests replace it to see what is asked for
    start: StartFetch,
    /// Symbols to fetch once the current fetch completes
    pending_symbols: Vec<String>,
    /// Selected date for news filtering (None = today)
    pub selected_date: Option<Date>,
    /// The clock, which tests replace
    now: fn() -> Timestamp,
    /// When the database was last read for what another process stored
    looked: Timestamp,
    /// Where days begin and end
    zone: TimeZone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    News,
    Stocks,
}

#[derive(Debug, Clone)]
pub struct StockBrowserState {
    pub available: Vec<AvailableStock>,
    pub selected: usize,
    pub filter: String,
    /// Why the last save failed
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct PanelErrors {
    /// Why saved news could not be loaded
    pub news: Option<String>,
    /// Why connectors have no new stories, by name
    pub connectors: BTreeMap<String, String>,
    /// Why the GitHub projects could not be loaded or are out of date
    pub projects: Option<String>,
    /// Why the past day on screen could not be loaded
    pub past_news: Option<String>,
    pub weather: Option<String>,
    pub stocks: Option<String>,
    /// Why the watchlist could not be loaded or changed. Fetched prices do not clear it.
    pub watchlist: Option<String>,
}

impl PanelErrors {
    pub fn news_panel(&self) -> Vec<String> {
        if let Some(error) = &self.past_news {
            return vec![error.clone()];
        }
        let connectors = self.connectors.iter();
        self.news
            .iter()
            .cloned()
            .chain(connectors.map(|(name, error)| format!("{name}: {error}")))
            .chain(self.projects.iter().map(|e| format!("GitHub: {e}")))
            .collect()
    }

    pub fn stocks_panel(&self) -> Vec<&str> {
        let errors = [&self.watchlist, &self.stocks];
        errors.into_iter().filter_map(|e| e.as_deref()).collect()
    }
}

impl App {
    pub fn new(config: Config, db: Database, zone: TimeZone) -> Self {
        let mut errors = PanelErrors::default();
        let latest_news = or_report(db.get_latest_news(), &mut errors.news, "Saved news");
        let news_times = or_report(db.get_batch_times(), &mut errors.news, "Saved news");
        let mut profile = Profile::new(&config);
        if let Some(user) = config.github.user() {
            let projects = db.get_projects(user);
            profile.set_projects(&or_report(projects, &mut errors.projects, "Saved projects"));
        }
        let weather = or_report(
            db.get_weather(&config.general.default_location),
            &mut errors.weather,
            "Saved weather",
        );

        let stored = db.get_watchlist_and_dismissed();
        let watchlist_loaded = stored.is_ok();
        let mut defaults_unsaved = false;
        let Watchlist {
            symbols: watchlist,
            dismissed,
        } = match stored {
            // Never set up. A list the user emptied has dismissed symbols instead.
            Ok(stored) if stored == Watchlist::default() => {
                let symbols = configured_watchlist(&config);
                db.change_watchlist(&symbols, &[]).unwrap_or_else(|e| {
                    defaults_unsaved = true;
                    errors.watchlist = Some(logged(format!("Watchlist not saved: {e}")));
                    Watchlist { symbols, ..stored }
                })
            }
            Ok(stored) => stored,
            // Show the defaults, but leave the stored list alone
            Err(e) => {
                errors.watchlist = Some(logged(format!("Watchlist not loaded: {e}")));
                Watchlist {
                    symbols: configured_watchlist(&config),
                    dismissed: Vec::new(),
                }
            }
        };
        let stocks = or_report(
            db.get_watchlist_stocks(),
            &mut errors.stocks,
            "Saved prices",
        );

        let fetcher = Arc::new(BackgroundFetcher::new(&config, &stocks));
        let start: StartFetch = {
            let fetcher = Arc::clone(&fetcher);
            Box::new(move |request, db, tx| {
                let fetcher = Arc::clone(&fetcher);
                tokio::spawn(async move { fetcher.run(request, db, tx).await })
            })
        };

        let mut app = Self {
            running: true,
            profile,
            config,
            db: Arc::new(Mutex::new(db)),
            news: Vec::new(),
            latest_news,
            news_times,
            past_news: Vec::new(),
            view: View::default(),
            connector: None,
            weather,
            story_weather: HashMap::new(),
            story_lookup: None,
            stocks,
            watchlist,
            watchlist_loaded,
            defaults_unsaved,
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
            start,
            pending_symbols: Vec::new(),
            selected_date: None,
            now: Timestamp::now,
            looked: Timestamp::now(),
            zone,
        };
        app.order_news();
        app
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
        if let Some(handle) = self.fetch_handle.take() {
            handle.abort();
        }

        // The full fetch below covers the whole watchlist
        self.pending_symbols.clear();
        self.story_weather.clear();
        self.story_lookup = None;

        self.spawn_fetch(FetchRequest::All(self.watchlist.clone()));
    }

    /// Replaces the fetch channel, so call only when no fetch is running
    fn spawn_fetch(&mut self, request: FetchRequest) {
        let (tx, rx) = mpsc::channel(FETCH_CHANNEL_CAPACITY);
        self.fetching = true;
        self.fetch_rx = Some(rx);
        self.fetch_handle = Some((self.start)(request, Arc::clone(&self.db), tx));
    }

    /// Process any pending fetch updates
    pub fn process_fetch_updates(&mut self) {
        while let Some(rx) = &mut self.fetch_rx {
            match rx.try_recv() {
                Ok(update) => self.apply_update(update),
                Err(mpsc::error::TryRecvError::Empty) => break,
                // The task ended without completing, so nothing more will arrive
                Err(mpsc::error::TryRecvError::Disconnected) => {
                    self.apply_update(FetchUpdate::Complete);
                }
            }
        }
        self.take_over_stored_data();
        self.update_story_weather();
    }

    /// Show what another process stored, such as the timer behind the phone page. An app that
    /// is always open would otherwise show the news of the day it was started, and fetching by
    /// itself would use up the sources' daily limits.
    fn take_over_stored_data(&mut self) {
        let now = (self.now)();
        // The clock can be set back
        if self.fetching || (now - self.looked).abs() < LOOK_INTERVAL {
            return;
        }
        self.looked = now;
        let location = &self.config.general.default_location;
        let read = |db: &Database| {
            let news_times = db.get_batch_times()?;
            let is_newer = |name: &str| news_times.get(name) > self.news_times.get(name);
            let newer: Vec<String> = self
                .connector_names()
                .filter(|name| is_newer(name))
                .map(String::from)
                .collect();
            let mut news = Vec::new();
            if !newer.is_empty() {
                news = db.get_latest_news()?;
                news.retain(|item| newer.contains(&item.connector));
            }
            let newer = newer.into_iter().map(|name| {
                let answered = news_times[&name];
                (name, answered)
            });
            Ok(Stored {
                news_times: newer.collect(),
                news,
                weather: db.get_weather(location)?,
                watchlist: db.get_watchlist_and_dismissed()?,
                stocks: db.get_watchlist_stocks()?,
            })
        };
        let stored: Result<Stored, Box<dyn std::error::Error + Send + Sync>> = read(&self.db());
        match stored {
            Ok(stored) => self.take_over(stored),
            Err(e) => log::warn!("Saved data not read again: {e}"),
        }
    }

    fn take_over(&mut self, stored: Stored) {
        if !stored.news_times.is_empty() {
            for name in stored.news_times.keys() {
                self.latest_news.retain(|item| item.connector != *name);
                self.errors.connectors.remove(name);
            }
            self.latest_news.extend(stored.news);
            self.news_times.extend(stored.news_times);
            self.load_past_news();
            self.reorder_around_selection();
        }

        let shown = self.weather.as_ref();
        if let Some(mut weather) = stored.weather {
            if shown.is_none_or(|shown| shown.fetched_at < weather.fetched_at) {
                // It is stored under the name in the config, not the provider's
                if let Some(shown) = shown {
                    weather.location = shown.location.clone();
                }
                self.weather = Some(weather);
                self.errors.weather = None;
            }
        }

        if self.watchlist_loaded && !self.defaults_unsaved {
            self.follow_watchlist(stored.watchlist);
        }
        let latest = |stocks: &[StockData]| stocks.iter().map(|stock| stock.fetched_at).max();
        if latest(&stored.stocks) > latest(&self.stocks) {
            self.stocks = stored.stocks;
            self.errors.stocks = None;
            self.sort_stocks();
        }
    }

    fn apply_update(&mut self, update: FetchUpdate) {
        match update {
            FetchUpdate::NewsUpdated(connector, items) => {
                let answered = items.first().map_or_else(self.now, |item| item.fetched_at);
                self.news_times.insert(connector.clone(), answered);
                self.latest_news.retain(|item| item.connector != connector);
                self.latest_news.extend(items);
                self.errors.news = None;
                self.errors.connectors.remove(&connector);
                // The fetch can have brought stories of that day too
                self.load_past_news();
                self.reorder_around_selection();
                let new_symbols = self.auto_populate_watchlist();
                self.pending_symbols.extend(new_symbols);
            }
            FetchUpdate::ProjectsUpdated(projects) => {
                self.profile.set_projects(&projects);
                self.errors.projects = None;
                self.reorder_around_selection();
            }
            FetchUpdate::WeatherUpdated(data) => {
                self.weather = Some(data);
                self.errors.weather = None;
            }
            FetchUpdate::StocksUpdated(stocks) => {
                self.stocks = stocks;
                self.errors.stocks = None;
                self.sort_stocks();
            }
            FetchUpdate::StocksAdded(new_stocks) => {
                for stock in new_stocks {
                    self.stocks.retain(|s| s.symbol != stock.symbol);
                    self.stocks.push(stock);
                }
                // Other stocks may still be out of date, so an error stays
                self.sort_stocks();
            }
            FetchUpdate::Error(source, message) => match source {
                FetchSource::Connector(name) => {
                    self.errors.connectors.insert(name, message);
                }
                FetchSource::Projects => self.errors.projects = Some(message),
                FetchSource::Weather => self.errors.weather = Some(message),
                FetchSource::Stocks => self.errors.stocks = Some(message),
                // A failed refresh concerns more stocks, so its message stays
                FetchSource::AddedStocks => {
                    self.errors.stocks.get_or_insert(message);
                }
            },
            FetchUpdate::Complete => {
                self.fetching = false;
                self.fetch_rx = None;
                self.fetch_handle = None;

                // Newly mentioned stocks waited for this: starting sooner would have
                // cancelled the fetch's weather and stock updates
                let symbols = std::mem::take(&mut self.pending_symbols);
                if !symbols.is_empty() {
                    self.spawn_fetch(FetchRequest::Stocks(symbols));
                }
            }
        }
    }

    /// Put stocks in watchlist order: the API answers in its own
    fn sort_stocks(&mut self) {
        let position = |s: &StockData| self.watchlist.iter().position(|w| *w == s.symbol);
        self.stocks
            .sort_by_key(|s| position(s).unwrap_or(usize::MAX));
    }

    /// Look up the weather for the selected story's city while it is on screen.
    ///
    /// One lookup runs at a time, so moving quickly through the headlines does not send
    /// a request for each. Results, failures included, last until the next refresh.
    fn update_story_weather(&mut self) {
        if let Some((location, mut result)) = self.story_lookup.take() {
            match result.try_recv() {
                Ok(weather) => {
                    if let Err(e) = &weather {
                        log::warn!("Weather for {location}: {e}");
                    }
                    self.story_weather.insert(location, weather);
                }
                Err(oneshot::error::TryRecvError::Empty) => {
                    self.story_lookup = Some((location, result));
                    return;
                }
                Err(oneshot::error::TryRecvError::Closed) => {
                    let error = Err("the lookup stopped".to_string());
                    self.story_weather.insert(location, error);
                }
            }
        }

        if !self.weather_expanded {
            return;
        }
        let Some((location, None)) = self.selected_story_weather() else {
            return;
        };
        let location = location.to_string();
        let (tx, rx) = oneshot::channel();
        let fetcher = Arc::clone(&self.fetcher);
        self.story_lookup = Some((location.clone(), rx));
        tokio::spawn(async move {
            let _ = tx.send(fetcher.weather_for(&location).await);
        });
    }

    /// The city the selected headline names, with its weather once known
    pub fn selected_story_weather(&self) -> Option<(&str, Option<&Result<WeatherData, String>>)> {
        let location = self
            .news
            .get(self.news_selected)?
            .item
            .location
            .as_deref()?;
        Some((location, self.story_weather.get(location)))
    }

    /// Set the story weather directly, so other crates can test how it is shown
    #[cfg(feature = "test-helpers")]
    pub fn set_story_weather(&mut self, location: &str, weather: Result<WeatherData, String>) {
        self.story_weather.insert(location.to_string(), weather);
    }

    pub fn is_running(&self) -> bool {
        self.running
    }

    pub fn quit(&mut self) {
        self.running = false;
    }

    pub fn toggle_weather(&mut self) {
        self.weather_expanded = !self.weather_expanded;
    }

    pub fn toggle_help(&mut self) {
        self.help_open = !self.help_open;
    }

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
        if !self.stock_browser_open {
            return;
        }
        if !self.watchlist_loaded {
            let reason = "Not saved: your stored watchlist could not be read, and saving \
                          would replace it. Restart to try again";
            self.stock_browser.error = Some(reason.to_string());
            return;
        }

        // Only what was changed here, because another process can have changed the rest
        let is_known = |symbol: &String| !self.defaults_unsaved && self.watchlist.contains(symbol);
        let listed = self.stock_browser.available.iter();
        let (ticked, unticked): (Vec<_>, Vec<_>) = listed.partition(|stock| stock.in_watchlist);
        let symbols = |stocks: Vec<&AvailableStock>, changed: &dyn Fn(&String) -> bool| {
            let symbols = stocks.into_iter().map(|stock| stock.symbol.clone());
            symbols.filter(changed).collect::<Vec<String>>()
        };
        let added = symbols(ticked, &|symbol| !is_known(symbol));
        let removed = symbols(unticked, &|symbol| self.watchlist.contains(symbol));

        let saved = self.db().change_watchlist(&added, &removed);
        match saved {
            Ok(watchlist) => {
                self.follow_watchlist(watchlist);
            }
            Err(e) => {
                let error = logged(format!("Watchlist not saved: {e}"));
                self.stock_browser.error = Some(error);
                return;
            }
        }
        self.defaults_unsaved = false;
        self.errors.watchlist = None;
        self.stock_browser_open = false;

        self.start_fetch();
    }

    /// Use the watchlist as it is stored now, also in an open browser. Returns the symbols
    /// that were not known here.
    fn follow_watchlist(&mut self, stored: Watchlist) -> Vec<String> {
        let old = std::mem::replace(&mut self.watchlist, stored.symbols);
        self.dismissed = stored.dismissed;
        for symbol in &old {
            if !self.watchlist.contains(symbol) {
                self.stock_browser.set(symbol, false);
                // The refresh may fail, and removed stocks should go either way
                self.stocks.retain(|stock| stock.symbol != *symbol);
            }
        }
        let mut added = self.watchlist.clone();
        added.retain(|symbol| !old.contains(symbol));
        for symbol in &added {
            // An open browser would otherwise remove the symbol again on save
            self.stock_browser.set(symbol, true);
        }
        added
    }

    fn order_news(&mut self) {
        self.news = self.ranked(self.view);
    }

    /// The stories to show in a view, ordered by it, the filter and the balance
    pub fn ranked(&self, view: View) -> Vec<Ranked> {
        let (stories, now) = match self.selected_date {
            None => (&self.latest_news, (self.now)()),
            // A past day looks as it did when it ended
            Some(date) => (&self.past_news, self.start_of_day(date + ONE_DAY)),
        };
        // Stories of connectors that were removed stay stored, but are not shown
        let shown: Vec<NewsItem> = stories
            .iter()
            .filter(|item| self.connector_names().any(|name| item.connector == name))
            .cloned()
            .collect();
        let source = self.connector.as_deref();
        rank(&shown, &self.profile, view, source, MAX_NEWS_ITEMS, now)
    }

    /// When a connector last answered. Those that did not are in `errors`.
    pub fn news_fetched(&self) -> Option<Timestamp> {
        let times = self.connector_names();
        times
            .filter_map(|name| self.news_times.get(name))
            .max()
            .copied()
    }

    /// Say why no stories are shown, and what can help
    pub fn why_no_news(&self) -> String {
        match self.why_empty(self.view) {
            (why, true) => format!("{why} Press 'r' to refresh."),
            (why, false) => why,
        }
    }

    /// Why a view has no stories, and whether a refresh can help
    pub fn why_empty(&self, view: View) -> (String, bool) {
        let source = self.connector.as_deref();
        let is_from_source = |item: &&NewsItem| match source {
            Some(source) => item.connector == source,
            None => self.connector_names().any(|name| item.connector == name),
        };
        let stories = match self.selected_date {
            None => &self.latest_news,
            Some(_) => &self.past_news,
        };
        let from_source = source.map_or(String::new(), |source| format!(" from {source}"));

        let mut refresh_helps = false;
        let why = if self.errors.past_news.is_some() {
            "The headlines for this day could not be loaded.".to_string()
        } else if self.connector_names().next().is_none() {
            "No sources. Add [[connectors]] to the config file.".to_string()
        } else if view == View::Projects && !self.profile.has_projects() {
            refresh_helps = true;
            "No GitHub projects were found.".to_string()
        } else if stories.iter().any(|item| is_from_source(&item)) {
            // They were left out by the order, and only muting and projects do that
            if view == View::Projects {
                format!("No stories{from_source} fit your GitHub projects.")
            } else {
                format!("All stories{from_source} are hidden by your muted words.")
            }
        } else if self.selected_date.is_some() {
            format!("No headlines{from_source} were saved for this day.")
        } else {
            refresh_helps = true;
            format!("No news{from_source}.")
        };
        (why, refresh_helps)
    }

    /// Order the stories again after some arrived. The selection stays on its story, so
    /// that connectors answering one by one do not move it. At the top it stays at the top.
    fn reorder_around_selection(&mut self) {
        let selected = match self.news_selected {
            0 => None,
            position => self.news.get(position).map(|ranked| ranked.item.clone()),
        };
        self.order_news();
        let place = |is_it: &dyn Fn(&NewsItem) -> bool| {
            self.news.iter().position(|ranked| is_it(&ranked.item))
        };
        self.news_selected = selected
            .and_then(|old| {
                place(&|new| (&new.connector, &new.id) == (&old.connector, &old.id))
                    // Another source's copy may be shown now
                    .or_else(|| place(&|new| same_page(new, &old)))
            })
            .unwrap_or(self.news_selected)
            .min(self.news.len().saturating_sub(1));
    }

    fn connectors(&self) -> impl Iterator<Item = &ConnectorConfig> {
        self.config.active_connectors().into_iter().flatten()
    }

    fn connector_names(&self) -> impl Iterator<Item = &str> {
        self.connectors().map(ConnectorConfig::name)
    }

    /// Switch between the orders the news can be shown in
    pub fn next_view(&mut self) {
        let views = self.views();
        let current = views.iter().position(|view| *view == self.view);
        let next = current.and_then(|position| views.get(position + 1));
        self.view = next.copied().unwrap_or_default();
        self.show_from_top();
    }

    /// The views to choose from
    pub fn views(&self) -> Vec<View> {
        let mut views = vec![View::ForYou, View::Rising, View::Latest];
        if self.config.github.is_set() {
            views.push(View::Projects);
        }
        views
    }

    /// Show only the first connector, then the next, and after the last all of them
    pub fn next_connector(&mut self) {
        let names: Vec<&str> = self.connector_names().collect();
        let current = self.connector.as_deref();
        let next = match names.iter().position(|name| Some(*name) == current) {
            None => names.first(),
            Some(position) => names.get(position + 1),
        };
        self.connector = next.map(|name| name.to_string());
        self.show_from_top();
    }

    /// How much popularity counts against interests, from 0 to 1
    pub fn virality(&self) -> f64 {
        self.profile.virality()
    }

    /// Shift the balance between interests and popularity until the app closes
    pub fn shift_virality(&mut self, by: f64) {
        self.profile.set_virality(self.profile.virality() + by);
        // Rising and Latest do not use the balance, so show a view that does
        if self.view != View::Projects {
            self.view = View::ForYou;
        }
        self.show_from_top();
    }

    fn show_from_top(&mut self) {
        self.news_selected = 0;
        self.order_news();
    }

    pub fn news_next(&mut self) {
        self.news_selected = (self.news_selected + 1) % self.news.len().max(1);
    }

    pub fn news_prev(&mut self) {
        let len = self.news.len().max(1);
        self.news_selected = (self.news_selected + len - 1) % len;
    }

    pub fn stock_browser_next(&mut self) {
        let len = self.stock_browser.filtered_stocks().len().max(1);
        self.stock_browser.selected = (self.stock_browser.selected + 1) % len;
    }

    pub fn stock_browser_prev(&mut self) {
        let len = self.stock_browser.filtered_stocks().len().max(1);
        self.stock_browser.selected = (self.stock_browser.selected + len - 1) % len;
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

    pub fn stock_browser_toggle(&mut self) {
        let StockBrowserState {
            available,
            selected,
            filter,
            ..
        } = &mut self.stock_browser;
        let matches = matches_filter(filter);
        if let Some(stock) = available.iter_mut().filter(|s| matches(s)).nth(*selected) {
            stock.in_watchlist = !stock.in_watchlist;
        }
    }

    pub fn next_panel(&mut self) {
        self.active_panel = match self.active_panel {
            Panel::News => Panel::Stocks,
            Panel::Stocks => Panel::News,
        };
    }

    fn today(&self) -> Date {
        self.zone.to_datetime((self.now)()).date()
    }

    /// The moment a date begins, which is later than midnight where a clock change skips it
    fn start_of_day(&self, date: Date) -> Timestamp {
        let start = self.zone.to_timestamp(date.into());
        // Fails only at the end of the calendar
        start.unwrap_or(Timestamp::MAX)
    }

    /// Get the date whose news is shown (today if None)
    pub fn effective_date(&self) -> Date {
        self.selected_date.unwrap_or_else(|| self.today())
    }

    /// Show the previous day's stored news (up to `NEWS_HISTORY_DAYS`, including today)
    pub fn date_prev(&mut self) {
        let date = self.effective_date() - ONE_DAY;
        if date > self.today() - ONE_DAY * NEWS_HISTORY_DAYS as i32 {
            self.show_date(date);
        }
    }

    /// Show the next day's news (up to today)
    pub fn date_next(&mut self) {
        if self.selected_date.is_some() {
            self.show_date(self.effective_date() + ONE_DAY);
        }
    }

    /// Return to today's news
    pub fn date_today(&mut self) {
        if self.selected_date.is_some() {
            self.show_date(self.today());
        }
    }

    /// Show the news for a date: the latest headlines for today, stored ones for the past
    fn show_date(&mut self, date: Date) {
        self.errors.past_news = None;
        self.past_news.clear();
        self.selected_date = (date < self.today()).then_some(date);
        self.load_past_news();
        self.show_from_top();
    }

    /// Read the stories of the selected day, if it is a past one
    fn load_past_news(&mut self) {
        let Some(date) = self.selected_date else {
            return;
        };
        let stored = self.db().get_news_between(
            self.start_of_day(date),
            self.start_of_day(date + ONE_DAY),
            MAX_PAST_NEWS_ITEMS,
        );
        match stored {
            Ok(news) => {
                self.past_news = news;
                self.errors.past_news = None;
            }
            Err(e) => {
                self.errors.past_news = Some(logged(format!("News not loaded: {}", e)));
            }
        }
    }

    /// Add stocks mentioned in the latest news headlines to the watchlist, except those the
    /// user removed. Returns the added symbols. Other connectors do not count: "Apple" on a
    /// technology site is rarely about its shares.
    fn auto_populate_watchlist(&mut self) -> Vec<String> {
        // Without the stored list there is no telling what the user has removed
        if !self.watchlist_loaded {
            return Vec::new();
        }
        let general_news: Vec<&str> = self
            .connectors()
            .filter(|c| c.kind == NEWSAPI)
            .map(|c| c.name())
            .collect();
        let mentioned = self
            .latest_news
            .iter()
            .filter(|news| general_news.contains(&news.connector.as_str()))
            .flat_map(|news| extract_symbols(&news.headline));
        let mut added: Vec<String> = Vec::new();
        for symbol in mentioned {
            let known = [&self.watchlist, &self.dismissed, &added];
            if !known.iter().any(|symbols| symbols.contains(&symbol)) {
                added.push(symbol);
            }
        }
        if added.is_empty() {
            return added;
        }

        let saved = {
            let db = self.db();
            // Saving the defaults at startup can have failed
            let defaults = match self.defaults_unsaved {
                true => db.change_watchlist(&self.watchlist, &[]).map(|_| ()),
                false => Ok(()),
            };
            defaults.and_then(|()| db.suggest_to_watchlist(&added))
        };
        match saved {
            Ok(watchlist) => {
                self.defaults_unsaved = false;
                self.errors.watchlist = None;
                self.follow_watchlist(watchlist)
            }
            Err(e) => {
                let symbols = added.join(", ");
                let error = format!("{symbols} not added to watchlist: {e}");
                self.errors.watchlist = Some(logged(error));
                Vec::new()
            }
        }
    }
}

/// Log a problem that is about to be shown
fn logged(message: String) -> String {
    log::warn!("{message}");
    message
}

/// Use saved data, or start without it and say why
fn or_report<T: Default, E: std::fmt::Display>(
    saved: Result<T, E>,
    error: &mut Option<String>,
    what: &str,
) -> T {
    saved.unwrap_or_else(|e| {
        *error = Some(logged(format!("{what} not loaded: {e}")));
        T::default()
    })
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

/// Match stocks whose symbol or name contains the filter, ignoring case
fn matches_filter(filter: &str) -> impl Fn(&AvailableStock) -> bool {
    let filter = filter.to_lowercase();
    move |stock| {
        stock.symbol.to_lowercase().contains(&filter) || stock.name.to_lowercase().contains(&filter)
    }
}

impl StockBrowserState {
    /// List the watchlist first, then the built-in stocks and anything removed earlier
    pub fn new(watchlist: &[String], dismissed: &[String]) -> Self {
        let mut available: Vec<AvailableStock> = Vec::new();

        let symbols = watchlist
            .iter()
            .map(String::as_str)
            .chain(POPULAR_STOCKS.iter().map(|(symbol, _)| *symbol))
            .chain(dismissed.iter().map(String::as_str));
        for symbol in symbols {
            if available.iter().any(|s| s.symbol == symbol) {
                continue;
            }
            let name = POPULAR_STOCKS.iter().find(|(s, _)| *s == symbol);
            available.push(AvailableStock {
                symbol: symbol.to_string(),
                name: name.map_or("", |(_, name)| name).to_string(),
                in_watchlist: watchlist.iter().any(|s| s == symbol),
            });
        }

        Self {
            available,
            selected: 0,
            filter: String::new(),
            error: None,
        }
    }

    /// Tick or untick a symbol, listing it first if needed
    fn set(&mut self, symbol: &str, in_watchlist: bool) {
        match self.available.iter_mut().find(|s| s.symbol == symbol) {
            Some(stock) => stock.in_watchlist = in_watchlist,
            None => self.available.push(AvailableStock {
                symbol: symbol.to_string(),
                name: String::new(),
                in_watchlist,
            }),
        }
    }

    pub fn filtered_stocks(&self) -> Vec<&AvailableStock> {
        let matches = matches_filter(&self.filter);
        self.available.iter().filter(|s| matches(s)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use data::models::{Project, Story};
    use data::test_helpers::{
        create_test_news_item, create_test_stock_data, create_test_story, create_test_weather_data,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    /// Without an API key a connector of this type is never built, so fetches started
    /// here make no network requests
    fn test_config() -> Config {
        Config {
            connectors: vec![ConnectorConfig::new(NEWSAPI)],
            ..Config::default()
        }
    }

    fn app_with_db(db: Database) -> App {
        App::new(test_config(), db, zone())
    }

    fn make_test_app() -> App {
        app_with_db(Database::in_memory().unwrap())
    }

    fn news(headlines: &[&str]) -> Vec<NewsItem> {
        headlines.iter().map(|h| create_test_news_item(h)).collect()
    }

    fn newsapi(items: Vec<NewsItem>) -> FetchUpdate {
        FetchUpdate::NewsUpdated(NEWSAPI.to_string(), items)
    }

    fn failed(connector: &str, message: &str) -> FetchUpdate {
        let source = FetchSource::Connector(connector.to_string());
        FetchUpdate::Error(source, message.to_string())
    }

    fn shown(app: &App) -> Vec<&str> {
        app.news.iter().map(|r| r.item.headline.as_str()).collect()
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
        db.store_news(&news(&["Cached"])).unwrap();
        db.add_to_watchlist("AAPL").unwrap();
        db.upsert_stocks(&[create_test_stock_data("AAPL")]).unwrap();

        let app = app_with_db(db);

        assert!(app.is_running());
        assert_eq!(app.news[0].item.headline, "Cached");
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
            let app = App::new(config, Database::in_memory().unwrap(), zone());

            assert_eq!(app.watchlist, expected);
            assert_eq!(app.db().get_watchlist().unwrap(), expected);
        }
    }

    #[test]
    fn configured_symbols_are_normalized() {
        let mut config = Config::default();
        config.general.default_watchlist = ["aapl", " MSFT ", "", "AAPL"].map(String::from).into();
        let app = App::new(config, Database::in_memory().unwrap(), zone());
        assert_eq!(app.watchlist, ["AAPL", "MSFT"]);
    }

    #[test]
    fn cached_weather_is_for_the_default_location() {
        let db = Database::in_memory().unwrap();
        db.store_news(&[story("Lead", "Boston, MA")]).unwrap();
        for location in ["New York,US", "Boston, MA"] {
            db.upsert_weather(&create_test_weather_data(location))
                .unwrap();
        }
        assert_eq!(app_with_db(db).weather.unwrap().location, "New York,US");
    }

    #[test]
    fn unreadable_saved_data_is_reported() {
        let db = Database::in_memory().unwrap();
        db.execute_batch("DROP TABLE news; DROP TABLE weather; DROP TABLE stocks")
            .unwrap();
        let errors = app_with_db(db).errors;
        for error in [errors.news, errors.weather, errors.stocks] {
            assert!(error.unwrap().contains("not loaded"));
        }
    }

    // === Story weather ===

    fn story(headline: &str, location: &str) -> NewsItem {
        NewsItem {
            location: Some(location.to_string()),
            url: None,
            ..create_test_news_item(headline)
        }
    }

    /// Let the lookup in progress finish and collect its result
    async fn finish_lookup(app: &mut App) {
        let (location, result) = app.story_lookup.take().expect("a lookup is running");
        let (tx, rx) = oneshot::channel();
        tx.send(result.await.unwrap()).unwrap();
        app.story_lookup = Some((location, rx));
        app.process_fetch_updates();
    }

    #[tokio::test]
    async fn story_weather_is_looked_up_only_while_expanded_and_only_once() {
        let mut app = make_test_app();
        app.news = vec![
            story("a", "Boston, MA").into(),
            create_test_news_item("b").into(),
        ];
        app.process_fetch_updates();
        assert!(app.story_lookup.is_none(), "collapsed");

        app.toggle_weather();
        app.process_fetch_updates();
        assert_eq!(app.story_lookup.as_ref().unwrap().0, "Boston, MA");
        finish_lookup(&mut app).await;

        // The test config has no key, so the lookup fails. It is kept, not repeated, and
        // does not touch the main weather error.
        let (location, weather) = app.selected_story_weather().unwrap();
        assert_eq!(location, "Boston, MA");
        assert!(weather.unwrap().is_err());
        assert!(app.story_lookup.is_none());
        assert!(app.errors.weather.is_none());

        app.news_next();
        app.process_fetch_updates();
        assert!(app.selected_story_weather().is_none());
        assert!(app.story_lookup.is_none(), "no city");

        app.start_fetch();
        assert!(app.story_weather.is_empty(), "refreshed");
    }

    #[tokio::test]
    async fn moving_through_headlines_runs_one_lookup_at_a_time() {
        let mut app = make_test_app();
        app.weather_expanded = true;
        app.news = ["Boston, MA", "Miami, FL", "Tampa, FL"]
            .map(|location| story(location, location).into())
            .into();
        app.process_fetch_updates();
        app.news_next();
        app.process_fetch_updates();
        app.news_next();
        app.process_fetch_updates();
        assert_eq!(app.story_lookup.as_ref().unwrap().0, "Boston, MA");

        finish_lookup(&mut app).await;
        assert_eq!(app.story_lookup.as_ref().unwrap().0, "Tampa, FL");
        assert!(!app.story_weather.contains_key("Miami, FL"));
    }

    // === Date navigation ===

    #[test]
    fn date_navigation_stays_within_the_week() {
        let mut app = make_test_app();
        app.now = evening;
        let today = jiff::civil::date(2026, 1, 15);
        assert_eq!(app.effective_date(), today);
        app.date_next();
        assert_eq!(app.selected_date, None);

        for _ in 0..10 {
            app.date_prev();
        }
        assert_eq!(app.selected_date, Some(today - ONE_DAY * 6));

        app.date_today();
        assert_eq!(app.selected_date, None);

        app.date_prev();
        app.date_next();
        assert_eq!(app.selected_date, None);
    }

    /// Chicago. In UTC it is already the next day.
    fn evening() -> Timestamp {
        "2026-01-15T21:00:00-06:00".parse().unwrap()
    }

    fn zone() -> TimeZone {
        TimeZone::posix("CST6CDT,M3.2.0,M11.1.0").unwrap()
    }

    /// The end of the day before the one of `evening`
    fn midnight() -> Timestamp {
        "2026-01-15T00:00:00-06:00".parse().unwrap()
    }

    #[test]
    fn past_days_show_stored_news_without_fetching() {
        let db = Database::in_memory().unwrap();
        let yesterday = NewsItem {
            published_at: midnight() - SignedDuration::from_hours(1),
            id: "yesterday".to_string(),
            ..create_test_news_item("Yesterday")
        };
        db.store_news(&[yesterday]).unwrap();
        db.store_news(&news(&["Today"])).unwrap();
        let mut app = app_with_db(db);
        app.now = evening;
        assert_eq!(app.news[0].item.headline, "Today");

        app.date_prev();
        assert_eq!(app.news.len(), 1);
        assert_eq!(app.news[0].item.headline, "Yesterday");
        assert!(!app.fetching);

        // A refresh that finishes meanwhile does not replace the day on screen
        deliver(&mut app, vec![newsapi(news(&["Fresh"]))]);
        assert_eq!(app.news[0].item.headline, "Yesterday");
        app.date_today();
        assert_eq!(app.news[0].item.headline, "Fresh");

        app.date_prev();
        app.date_prev();
        assert!(app.news.is_empty());

        // Unless the refresh brought stories of that day
        let late = NewsItem {
            published_at: midnight() - SignedDuration::from_hours(30),
            ..post(NEWSAPI, "Late", 0, 1)
        };
        app.db().store_news(std::slice::from_ref(&late)).unwrap();
        deliver(&mut app, vec![newsapi(vec![late])]);
        assert_eq!(shown(&app), ["Late"]);
    }

    #[test]
    fn a_day_that_fails_to_load_keeps_its_own_error() {
        let mut app = make_test_app();
        let execute = |app: &App, sql: &str| app.db().execute_batch(sql).unwrap();
        execute(&app, "ALTER TABLE news RENAME TO hidden");
        app.date_prev();
        assert!(app.errors.news_panel()[0].starts_with("News not loaded"));

        // Fresh headlines say nothing about the day on screen
        deliver(&mut app, vec![newsapi(news(&["Fresh"]))]);
        assert!(!app.errors.news_panel().is_empty());

        execute(&app, "ALTER TABLE hidden RENAME TO news");
        app.date_prev();
        assert!(app.errors.news_panel().is_empty());
    }

    #[test]
    fn changing_the_day_or_filter_resets_the_selection() {
        let mut app = make_test_app();
        app.news_selected = 3;
        app.date_prev();
        assert_eq!(app.news_selected, 0);

        app.open_stock_browser();
        app.stock_browser.selected = 3;
        app.stock_browser_type('a');
        assert_eq!(app.stock_browser.selected, 0);
        app.stock_browser.selected = 3;
        app.stock_browser_backspace();
        assert_eq!(app.stock_browser.selected, 0);
    }

    // === News ===

    #[test]
    fn news_navigation_wraps() {
        let mut app = make_test_app();
        app.news = news(&["a", "b", "c"])
            .into_iter()
            .map(Ranked::from)
            .collect();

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

    /// An app with two connectors that cannot be built, so nothing is fetched
    fn two_site_app(db: Database) -> App {
        let config = "[[connectors]]\ntype = 'x'\nname = 'one'\n\
                      [[connectors]]\ntype = 'x'\nname = 'two'\n\
                      [[connectors]]\ntype = 'x'\nname = 'off'\nenabled = false\n\
                      [interests.topics]\nrust = 2";
        App::new(toml::from_str(config).unwrap(), db, zone())
    }

    fn post(connector: &str, headline: &str, minutes_old: i64, score: u32) -> NewsItem {
        let story = Story {
            published_at: Some(Timestamp::now() - SignedDuration::from_mins(minutes_old)),
            score: Some(score),
            ..create_test_story(headline)
        };
        NewsItem::new(story, connector, Timestamp::now())
    }

    fn posts(connector: &str, items: Vec<NewsItem>) -> FetchUpdate {
        FetchUpdate::NewsUpdated(connector.to_string(), items)
    }

    #[test]
    fn connectors_are_updated_one_by_one_and_ordered_together() {
        let mut app = two_site_app(Database::in_memory().unwrap());
        app.next_view();
        app.next_view();
        assert_eq!(app.view, View::Latest);

        deliver(
            &mut app,
            vec![
                posts(
                    "one",
                    vec![post("one", "Old", 90, 1), post("one", "New", 10, 1)],
                ),
                posts("two", vec![post("two", "Middle", 50, 1)]),
                failed("one", "HTTP 500"),
                failed("two", "HTTP 404"),
            ],
        );
        assert_eq!(shown(&app), ["New", "Middle", "Old"]);
        let errors = app.errors.news_panel();
        assert_eq!(errors, ["one: HTTP 500", "two: HTTP 404"]);

        deliver(
            &mut app,
            vec![posts("one", vec![post("one", "Newest", 1, 1)])],
        );
        assert_eq!(shown(&app), ["Newest", "Middle"]);
        assert_eq!(app.errors.news_panel(), ["two: HTTP 404"]);
    }

    #[test]
    fn the_selection_follows_its_story_but_stays_at_the_top() {
        let mut app = two_site_app(Database::in_memory().unwrap());
        app.view = View::Latest;
        let first = || vec![post("one", "Newer", 20, 1), post("one", "Older", 40, 1)];
        deliver(&mut app, vec![posts("one", first())]);
        app.news_next();
        deliver(
            &mut app,
            vec![posts("two", vec![post("two", "Newest", 5, 1)])],
        );
        assert_eq!(shown(&app), ["Newest", "Newer", "Older"]);
        assert_eq!(app.news_selected, 2);

        app.news_next();
        assert_eq!(app.news_selected, 0);
        deliver(
            &mut app,
            vec![posts("two", vec![post("two", "Later", 1, 1)])],
        );
        assert_eq!(app.news_selected, 0);
    }

    #[test]
    fn the_selection_follows_its_story_to_a_more_popular_copy() {
        let mut app = two_site_app(Database::in_memory().unwrap());
        let mut story = post("one", "Shared", 9, 1);
        story.url = Some("https://example.com/shared".to_string());
        let mut others = vec![post("one", "First", 1, 1), post("one", "Second", 2, 1)];
        others.push(story.clone());
        deliver(&mut app, vec![posts("one", others)]);
        app.view = View::Latest;
        app.show_from_top();
        app.news_prev();
        assert_eq!(shown(&app)[app.news_selected], "Shared");

        let mut stories: Vec<_> = (0..5)
            .map(|n| post("two", &format!("Usual {n}"), 5, 10))
            .collect();
        stories.push(NewsItem {
            url: Some("https://www.example.com/shared?utm_source=two".to_string()),
            ..post("two", "Shared too", 0, 100)
        });
        deliver(&mut app, vec![posts("two", stories)]);
        assert_eq!(shown(&app)[app.news_selected], "Shared too");
    }

    #[test]
    fn sources_of_the_same_name_do_not_stop_the_filter() {
        let mut app = two_site_app(Database::in_memory().unwrap());
        app.config.connectors = ["a", "a", "b", "a"].map(ConnectorConfig::new).into();
        let mut seen = Vec::new();
        for _ in 0..4 {
            app.next_connector();
            seen.push(app.connector.clone());
        }
        let name = |name: &str| Some(name.to_string());
        assert_eq!(seen, [name("a"), name("b"), None, name("a")]);
    }

    #[test]
    fn a_day_whose_midnight_is_skipped_starts_an_hour_later() {
        // Santiago, where clocks go from 24:00 to 01:00 on 6 September 2026
        let mut app = make_test_app();
        app.zone = TimeZone::posix("<-04>4<-03>,M9.1.6/24,M4.1.6/24").unwrap();
        let date = jiff::civil::date(2026, 9, 6);
        let start = app.start_of_day(date);
        assert_eq!(start.to_string(), "2026-09-06T04:00:00Z");
        let start = app.start_of_day(date + ONE_DAY);
        assert_eq!(start.to_string(), "2026-09-07T03:00:00Z");
    }

    #[test]
    fn view_filter_and_balance_change_what_is_shown() {
        let mut app = two_site_app(Database::in_memory().unwrap());
        let usual = |n: i64| post("one", &format!("Topic{n} number{n}"), 60, 10);
        let mut items: Vec<_> = (0..4).map(usual).collect();
        items.push(post("one", "Learning Rust", 60, 2));
        items.push(post("one", "Everyone reads this", 60, 200));
        deliver(
            &mut app,
            vec![
                posts("one", items),
                posts("two", vec![post("two", "Elsewhere", 600, 1)]),
            ],
        );

        app.shift_virality(-1.0);
        assert_eq!(app.virality(), 0.0);
        assert_eq!(shown(&app)[0], "Learning Rust");
        app.news_next();
        app.next_view();
        assert_eq!((app.view, app.news_selected), (View::Rising, 0));
        assert_eq!(shown(&app)[0], "Everyone reads this");
        app.shift_virality(2.0);
        assert_eq!((app.view, app.virality()), (View::ForYou, 1.0));
        assert_eq!(shown(&app)[0], "Everyone reads this");

        app.next_connector();
        assert_eq!(app.connector.as_deref(), Some("one"));
        app.next_connector();
        assert_eq!(shown(&app), ["Elsewhere"]);
        app.next_connector();
        assert_eq!((&app.connector, app.news.len()), (&None, 7));
    }

    #[test]
    fn the_projects_view_follows_the_projects_on_github() {
        let project = |word: &str| Project {
            name: "app".to_string(),
            words: vec![word.to_string()],
        };
        let db = Database::in_memory().unwrap();
        db.store_news(&[
            post("one", "Rust news", 5, 1),
            post("one", "Zig news", 9, 1),
        ])
        .unwrap();
        db.set_projects("ana", &[project("rust")]).unwrap();
        let config = "github.user = 'ana'\n[[connectors]]\ntype = 'x'\nname = 'one'";
        let mut app = App::new(toml::from_str(config).unwrap(), db, zone());

        // What was saved is used until GitHub answers, and if it does not
        for _ in 0..3 {
            app.next_view();
        }
        assert_eq!((app.view, shown(&app)), (View::Projects, vec!["Rust news"]));
        let failure = FetchUpdate::Error(FetchSource::Projects, "HTTP 500".to_string());
        deliver(&mut app, vec![failure]);
        assert_eq!(shown(&app), ["Rust news"]);
        assert_eq!(app.errors.news_panel(), ["GitHub: HTTP 500"]);

        let update = FetchUpdate::ProjectsUpdated(vec![project("zig")]);
        deliver(&mut app, vec![update]);
        assert_eq!(shown(&app), ["Zig news"]);
        assert!(app.errors.news_panel().is_empty());

        app.shift_virality(0.1);
        assert_eq!(app.view, View::Projects);
        app.next_view();
        assert_eq!(app.view, View::ForYou);
    }

    #[test]
    fn without_projects_there_is_no_view_for_them() {
        let mut app = make_test_app();
        for expected in [View::Rising, View::Latest, View::ForYou] {
            app.next_view();
            assert_eq!(app.view, expected);
        }
    }

    #[test]
    fn saved_stories_of_a_removed_connector_are_not_shown() {
        let db = Database::in_memory().unwrap();
        for connector in ["one", "off", "gone"] {
            db.store_news(&[post(connector, connector, 5, 1)]).unwrap();
        }
        assert_eq!(shown(&two_site_app(db)), ["one"]);
    }

    #[test]
    fn past_days_are_ordered_by_interest_too() {
        let db = Database::in_memory().unwrap();
        let day = midnight() - SignedDuration::from_hours(6);
        for (headline, hours) in [("Learning Rust", 0), ("Something else", 1)] {
            let mut item = post("one", headline, 0, 1);
            item.published_at = day + SignedDuration::from_hours(hours);
            item.fetched_at = item.published_at;
            db.store_news(&[item]).unwrap();
        }
        let mut app = two_site_app(db);
        app.now = evening;
        app.date_prev();
        assert_eq!(shown(&app), ["Learning Rust", "Something else"]);
        app.view = View::Rising;
        app.next_view();
        assert_eq!(shown(&app), ["Something else", "Learning Rust"]);
    }

    #[test]
    fn a_past_day_marks_what_was_rising_when_it_ended() {
        let db = Database::in_memory().unwrap();
        let end = midnight();
        let usual = (0..5).map(|n| (format!("Topic{n} number{n}"), 10));
        for (headline, score) in usual.chain([("Fast".to_string(), 200)]) {
            let mut item = post("one", &headline, 0, score);
            item.published_at = end - SignedDuration::from_hours(4);
            item.fetched_at = end;
            db.store_news(&[item]).unwrap();
        }
        let mut app = two_site_app(db);
        app.now = evening;
        app.date_prev();
        let rising: Vec<_> = app.news.iter().filter(|story| story.rising).collect();
        assert_eq!(rising.len(), 1);
        assert_eq!(rising[0].item.headline, "Fast");
    }

    /// Failed refreshes must not make old news look new
    #[test]
    fn news_is_as_old_as_the_last_answer_of_a_connector_in_use() {
        let at = |hour| midnight() + SignedDuration::from_hours(hour);
        let db = Database::in_memory().unwrap();
        db.set_batch_time("one", at(2)).unwrap();
        db.set_batch_time("removed", at(9)).unwrap();
        let mut app = two_site_app(db);
        app.now = evening;
        assert_eq!(app.news_fetched(), Some(at(2)));

        deliver(&mut app, vec![failed("one", "down"), failed("two", "down")]);
        assert_eq!(app.news_fetched(), Some(at(2)));

        let story = NewsItem {
            fetched_at: at(5),
            ..post("two", "New", 5, 1)
        };
        deliver(&mut app, vec![posts("two", vec![story])]);
        assert_eq!(app.news_fetched(), Some(at(5)));
        // An answer without stories is an answer
        deliver(&mut app, vec![posts("one", Vec::new())]);
        assert_eq!(app.news_fetched(), Some(evening()));
    }

    #[test]
    fn an_empty_list_says_why() {
        let mut app = two_site_app(Database::in_memory().unwrap());
        assert_eq!(app.why_no_news(), "No news. Press 'r' to refresh.");
        app.next_connector();
        assert_eq!(app.why_no_news(), "No news from one. Press 'r' to refresh.");

        app.config.interests.mute = vec!["election".to_string()];
        app.profile = Profile::new(&app.config);
        let story = post("two", "Election today", 5, 1);
        deliver(&mut app, vec![posts("two", vec![story])]);
        assert_eq!(app.why_no_news(), "No news from one. Press 'r' to refresh.");
        app.next_connector();
        let muted = "All stories from two are hidden by your muted words.";
        assert!(app.news.is_empty());
        assert_eq!(app.why_no_news(), muted);
        app.next_connector();
        let muted = "All stories are hidden by your muted words.";
        assert_eq!(app.why_no_news(), muted);

        app.view = View::Projects;
        let none = "No GitHub projects were found. Press 'r' to refresh.";
        assert_eq!(app.why_no_news(), none);
        app.profile.set_projects(&[Project {
            name: "app".to_string(),
            words: vec!["ratatui".to_string()],
        }]);
        assert_eq!(app.why_no_news(), "No stories fit your GitHub projects.");

        app.view = View::Latest;
        app.date_prev();
        assert_eq!(app.why_no_news(), "No headlines were saved for this day.");
        app.config.connectors.clear();
        assert!(app.why_no_news().starts_with("No sources."));
    }

    #[test]
    fn a_newsapi_connector_with_another_name_adds_stocks_too() {
        let config = "[[connectors]]\ntype = 'newsapi'\nname = 'Headlines'";
        let db = Database::in_memory().unwrap();
        let mut app = App::new(toml::from_str(config).unwrap(), db, zone());
        let story = vec![post("Headlines", "Tesla opens factory", 5, 1)];
        deliver(&mut app, vec![posts("Headlines", story)]);
        assert!(app.watchlist.contains(&"TSLA".to_string()));
    }

    #[test]
    fn only_general_news_adds_stocks() {
        let mut app = two_site_app(Database::in_memory().unwrap());
        let story = vec![post("one", "Tesla opens factory", 5, 1)];
        deliver(&mut app, vec![posts("one", story)]);
        assert!(!app.watchlist.contains(&"TSLA".to_string()));
    }

    #[test]
    fn news_update_clamps_selection() {
        let mut app = make_test_app();
        app.news_selected = 9;
        deliver(&mut app, vec![newsapi(news(&["a", "b"]))]);
        assert_eq!(app.news_selected, 1);

        deliver(&mut app, vec![newsapi(Vec::new())]);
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
                failed(NEWSAPI, "n"),
                FetchUpdate::Error(FetchSource::Weather, "w".to_string()),
                FetchUpdate::Error(FetchSource::Stocks, "s".to_string()),
                FetchUpdate::Complete,
            ],
        );
        assert_eq!(app.errors.news_panel(), ["newsapi: n"]);
        assert_eq!(app.errors.weather.as_deref(), Some("w"));
        assert_eq!(app.errors.stocks.as_deref(), Some("s"));
        assert!(!app.fetching);
    }

    /// Record the requests the app makes instead of carrying them out
    fn record_requests(app: &mut App) -> Rc<RefCell<Vec<FetchRequest>>> {
        let requests = Rc::new(RefCell::new(Vec::new()));
        let recorded = Rc::clone(&requests);
        app.start = Box::new(move |request, _, _| {
            recorded.borrow_mut().push(request);
            tokio::spawn(std::future::ready(()))
        });
        requests
    }

    #[tokio::test]
    async fn only_newly_mentioned_stocks_are_fetched_after_a_refresh() {
        let mut app = make_test_app();
        let requests = record_requests(&mut app);
        let symbols = |symbols: &[&str]| symbols.iter().map(|s| s.to_string()).collect();

        app.start_fetch();
        let all = FetchRequest::All(symbols(&["SPY", "QQQ", "DIA"]));
        assert_eq!(requests.take(), [all]);

        let headlines = news(&["Tesla opens factory", "Nvidia rallies"]);
        deliver(&mut app, vec![newsapi(headlines), FetchUpdate::Complete]);
        let added = FetchRequest::Stocks(symbols(&["TSLA", "NVDA"]));
        assert_eq!(requests.take(), [added]);

        // Neither is new the next time
        let headlines = news(&["Tesla opens factory"]);
        deliver(&mut app, vec![newsapi(headlines), FetchUpdate::Complete]);
        assert!(requests.take().is_empty());
    }

    #[tokio::test]
    async fn new_mentions_do_not_interrupt_the_running_fetch() {
        let mut app = make_test_app();
        let (tx, rx) = mpsc::channel(FETCH_CHANNEL_CAPACITY);
        app.fetching = true;
        app.fetch_rx = Some(rx);
        app.fetch_handle = Some(tokio::spawn(std::future::pending()));

        // News lands first and mentions a company outside the watchlist
        let _ = tx.try_send(newsapi(news(&["Tesla opens factory"])));
        app.process_fetch_updates();
        assert!(app.watchlist.contains(&"TSLA".to_string()));

        // The rest of the same fetch arrives on a later tick
        let _ = tx.try_send(FetchUpdate::WeatherUpdated(create_test_weather_data(
            "Boston",
        )));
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

        // It asked for stocks only: without keys, a full fetch would report every panel
        assert!(app.errors.stocks.is_some());
        assert!(app.errors.news_panel().is_empty() && app.errors.weather.is_none());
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

        let added =
            |message: &str| FetchUpdate::Error(FetchSource::AddedStocks, message.to_string());
        deliver(&mut app, vec![added("No quote for X")]);
        assert_eq!(app.errors.stocks.as_deref(), Some("HTTP 500"));
        app.errors.stocks = None;
        deliver(&mut app, vec![added("No quote for X")]);
        assert_eq!(app.errors.stocks.as_deref(), Some("No quote for X"));
    }

    #[test]
    fn a_fetch_that_dies_stops_the_refresh_indicator() {
        let mut app = make_test_app();
        app.fetching = true;
        deliver(&mut app, vec![newsapi(news(&["a"]))]);
        assert_eq!(app.news.len(), 1);

        // The sender is gone by the next tick
        app.process_fetch_updates();
        assert!(!app.fetching);
    }

    #[tokio::test]
    async fn errors_stay_visible_until_their_panel_updates() {
        let mut app = make_test_app();
        let error = || Some("failed".to_string());
        app.errors = PanelErrors {
            news: error(),
            connectors: [(NEWSAPI.to_string(), "failed".to_string())].into(),
            projects: error(),
            weather: error(),
            stocks: error(),
            watchlist: error(),
            past_news: None,
        };
        app.start_fetch();
        assert!(app.errors.stocks.is_some());

        deliver(&mut app, vec![newsapi(Vec::new())]);
        assert_eq!(app.errors.news_panel(), ["GitHub: failed"]);
        deliver(&mut app, vec![FetchUpdate::ProjectsUpdated(Vec::new())]);
        assert!(app.errors.news_panel().is_empty() && app.errors.weather.is_some());
        let weather = create_test_weather_data("Boston");
        deliver(&mut app, vec![FetchUpdate::WeatherUpdated(weather)]);
        assert!(app.errors.weather.is_none() && app.errors.stocks.is_some());
        deliver(&mut app, vec![FetchUpdate::StocksUpdated(Vec::new())]);
        assert!(app.errors.stocks.is_none());

        // Prices say nothing about the watchlist
        assert_eq!(app.errors.stocks_panel(), ["failed"]);
        app.errors.stocks = Some("HTTP 500".to_string());
        assert_eq!(app.errors.stocks_panel(), ["failed", "HTTP 500"]);
    }

    #[tokio::test]
    async fn saving_the_browser_replaces_a_running_fetch() {
        let mut app = make_test_app();
        app.fetching = true;
        let old = tokio::spawn(std::future::pending());
        let old_status = old.abort_handle();
        app.fetch_handle = Some(old);

        app.open_stock_browser();
        app.save_stock_browser();

        let new = app.fetch_handle.take().unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), new)
            .await
            .expect("the new fetch finishes")
            .unwrap();
        assert!(old_status.is_finished());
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

        let mut app = app_with_db(db);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
        let error = app.errors.stocks_panel()[0];
        assert!(error.starts_with("Watchlist not loaded"), "{error}");

        // Neither headlines nor the browser may change a list that was not read
        deliver(&mut app, vec![newsapi(news(&["Netflix rallies"]))]);
        assert!(!app.watchlist.contains(&"NFLX".to_string()));
        app.open_stock_browser();
        app.save_stock_browser();
        assert!(app.stock_browser_open);
        let error = app.stock_browser.error.as_deref().unwrap();
        assert!(error.contains("could not be read"), "{error}");

        let db = app.db();
        db.execute_batch("UPDATE watchlist SET symbol = 'TSLA' WHERE symbol = x'FF'")
            .unwrap();
        assert_eq!(db.get_watchlist().unwrap(), ["NFLX", "TSLA"]);
    }

    #[test]
    fn unreadable_removed_symbols_do_not_look_like_a_first_run() {
        let db = Database::in_memory().unwrap();
        db.execute_batch("INSERT INTO dismissed_symbols VALUES (x'FF')")
            .unwrap();
        let app = app_with_db(db);
        assert!(app.errors.watchlist.is_some());
        assert!(app.db().get_watchlist().unwrap().is_empty());
    }

    #[test]
    fn a_headline_stock_that_cannot_be_saved_is_reported() {
        let mut app = make_test_app();
        app.db().execute_batch("DROP TABLE watchlist").unwrap();
        deliver(&mut app, vec![newsapi(news(&["Tesla rallies"]))]);
        let error = app.errors.stocks_panel()[0];
        assert!(error.starts_with("TSLA not added"), "{error}");
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
    }

    #[test]
    fn defaults_that_were_not_saved_are_saved_with_the_next_stock() {
        let db = Database::in_memory().unwrap();
        db.execute_batch(
            "CREATE TRIGGER full BEFORE INSERT ON watchlist
             BEGIN SELECT RAISE(ABORT, 'disk full'); END",
        )
        .unwrap();
        let mut app = app_with_db(db);
        assert!(app.errors.watchlist.is_some());
        app.db().execute_batch("DROP TRIGGER full").unwrap();

        deliver(&mut app, vec![newsapi(news(&["Tesla rallies"]))]);
        assert_eq!(app.errors.watchlist, None);
        let stored = app.db().get_watchlist().unwrap();
        assert_eq!(stored, ["SPY", "QQQ", "DIA", "TSLA"]);
    }

    #[test]
    fn removed_symbols_are_remembered_across_restarts() {
        let db = Database::in_memory().unwrap();
        let symbols = ["SPY", "NFLX", "TSLA"].map(String::from);
        db.change_watchlist(&symbols, &[]).unwrap();
        db.change_watchlist(&[], &symbols[1..]).unwrap();
        let mut app = app_with_db(db);
        deliver(&mut app, vec![newsapi(news(&["Tesla opens factory"]))]);
        assert_eq!(app.watchlist, ["SPY"]);

        app.open_stock_browser();
        let mut available = app.stock_browser.available.iter();
        let nflx = available.find(|s| s.symbol == "NFLX");
        assert!(!nflx.unwrap().in_watchlist);
    }

    /// Two processes with one database: the terminal, and the timer behind the phone page
    fn two_apps(name: &str) -> (App, App, std::path::PathBuf) {
        let name = format!("two-apps-{}-{name}.db", std::process::id());
        let path = std::env::temp_dir().join(name);
        let open = || app_with_db(Database::open(&path).unwrap());
        (open(), open(), path)
    }

    #[tokio::test]
    async fn saving_the_browser_keeps_what_another_process_changed() {
        let (mut terminal, mut timer, path) = two_apps("save");
        // The timer adds a stock that the terminal does not know of
        deliver(&mut timer, vec![newsapi(news(&["Nvidia rallies"]))]);
        assert_eq!(timer.watchlist, ["SPY", "QQQ", "DIA", "NVDA"]);

        terminal.open_stock_browser();
        terminal.stock_browser_toggle();
        terminal.save_stock_browser();
        assert_eq!(terminal.watchlist, ["QQQ", "DIA", "NVDA"]);
        assert_eq!(terminal.dismissed, ["SPY"]);

        // The timer does not know yet that SPY was removed
        timer.watchlist.retain(|symbol| symbol != "SPY");
        timer.latest_news = news(&["Tesla and Netflix rally"]);
        terminal
            .db()
            .change_watchlist(&[], &["TSLA".to_string()])
            .unwrap();
        assert_eq!(timer.auto_populate_watchlist(), ["NFLX"]);
        assert_eq!(timer.watchlist, ["QQQ", "DIA", "NVDA", "NFLX"]);
        assert_eq!(timer.dismissed, ["SPY", "TSLA"]);

        // Nor does the terminal add back what it does not know to be removed
        let dia = ["DIA".to_string()];
        timer.db().change_watchlist(&[], &dia).unwrap();
        terminal.open_stock_browser();
        terminal.save_stock_browser();
        assert_eq!(terminal.watchlist, ["QQQ", "NVDA", "NFLX"]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn what_another_process_stored_is_shown_without_fetching() {
        let (mut terminal, timer, path) = two_apps("follow");
        let requests = record_requests(&mut terminal);
        let later = Timestamp::now() + SignedDuration::from_mins(5);
        terminal
            .errors
            .connectors
            .insert(NEWSAPI.into(), "down".into());
        terminal.errors.weather = Some("down".into());
        terminal.errors.stocks = Some("down".into());
        terminal.weather = Some(create_test_weather_data("New York"));
        terminal.open_stock_browser();
        {
            let db = timer.db();
            let story = NewsItem {
                fetched_at: later,
                ..create_test_news_item("New")
            };
            db.store_news(&[story]).unwrap();
            let mut weather = create_test_weather_data(&terminal.config.general.default_location);
            (weather.temperature, weather.fetched_at) = (Some(1.0), later);
            db.upsert_weather(&weather).unwrap();
            let change = |symbol: &str| [symbol.to_string()];
            db.change_watchlist(&change("AMD"), &change("QQQ")).unwrap();
            let stocks = ["DIA", "AMD"].map(create_test_stock_data);
            db.upsert_stocks(&stocks).unwrap();
        }
        terminal.process_fetch_updates();
        assert!(terminal.news.is_empty(), "it does not look all the time");

        terminal.looked -= LOOK_INTERVAL;
        terminal.process_fetch_updates();
        assert_eq!(shown(&terminal), ["New"]);
        assert_eq!(terminal.news_fetched(), Some(later));
        let weather = terminal.weather.as_ref().unwrap();
        assert_eq!(weather.temperature, Some(1.0));
        assert_eq!(weather.location, "New York");
        assert_eq!(terminal.watchlist, ["SPY", "DIA", "AMD"]);
        let symbols: Vec<_> = terminal.stocks.iter().map(|s| &s.symbol).collect();
        assert_eq!(symbols, ["DIA", "AMD"]);
        let ticked = terminal.stock_browser.available.iter();
        let ticked = ticked.filter(|s| s.in_watchlist).count();
        assert_eq!(ticked, 3);
        assert!(terminal.errors.news_panel().is_empty());
        assert!(terminal.errors.weather.is_none() && terminal.errors.stocks.is_none());
        assert!(requests.borrow().is_empty(), "nothing was fetched");
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn a_removed_stock_leaves_the_screen_at_once() {
        let mut app = make_test_app();
        app.stocks = ["SPY", "QQQ"].map(create_test_stock_data).into();
        app.open_stock_browser();
        app.stock_browser_toggle();
        app.save_stock_browser();
        assert_eq!(app.stocks.len(), 1);
        assert_eq!(app.stocks[0].symbol, "QQQ");
    }

    #[test]
    fn saving_a_closed_browser_does_nothing() {
        let mut app = make_test_app();
        app.save_stock_browser();
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
        assert!(!app.fetching);
    }

    // Starting a fetch would panic here, because there is no async runtime
    #[test]
    fn a_failed_save_keeps_the_stock_browser_open_and_the_watchlist_unchanged() {
        let mut app = make_test_app();
        app.db()
            .execute_batch(
                "CREATE TRIGGER full BEFORE DELETE ON watchlist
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
        assert_eq!(app.db().get_watchlist().unwrap(), app.watchlist);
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
        let db = std::mem::replace(&mut *app.db(), Database::in_memory().unwrap());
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
    fn mentioned_companies_join_the_watchlist_once() {
        let mut app = make_test_app();
        app.latest_news = news(&[
            "Tesla announces new factory",
            "Tesla stock surges",
            "Markets mixed today",
        ]);

        assert_eq!(app.auto_populate_watchlist(), ["TSLA"]);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA", "TSLA"]);
        assert_eq!(app.db().get_watchlist().unwrap(), app.watchlist);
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
        assert_eq!(app.db().get_watchlist().unwrap(), app.watchlist);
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
        deliver(&mut app, vec![newsapi(news(&["Tesla opens factory"]))]);
        assert!(app.watchlist.contains(&"TSLA".to_string()));

        app.open_stock_browser();
        app.stock_browser.filter = "tsla".to_string();
        app.stock_browser_toggle();
        app.save_stock_browser();
        deliver(&mut app, vec![newsapi(news(&["Tesla opens factory"]))]);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA"]);
    }
}
