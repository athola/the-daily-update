//! SQLite database operations

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

use super::models::{clean_text, NewsItem, StockData, WeatherData};

/// Database wrapper
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open or create database at the given path
    pub fn open(path: &Path) -> Result<Self> {
        // SQLite reads the file only when the schema is checked, so cover both steps
        Connection::open(path)
            .map_err(anyhow::Error::from)
            .and_then(Self::from_connection)
            .with_context(|| {
                format!(
                    "Failed to open the database {:?}. If it is damaged, move or delete it \
                     to start fresh. That also resets your watchlist",
                    path
                )
            })
    }

    /// Create an in-memory database (for testing)
    pub fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
    }

    /// Run raw SQL, so tests can damage the database and check how failures are handled
    #[cfg(any(test, feature = "test-helpers"))]
    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        Ok(self.conn.execute_batch(sql)?)
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        let db = Self { conn };
        db.initialize_schema()?;
        Ok(db)
    }

    /// Initialize database schema
    fn initialize_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS news (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                headline TEXT NOT NULL,
                source TEXT,
                url TEXT,
                location TEXT,
                published_at TEXT NOT NULL,
                fetched_at TEXT DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS weather (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                location TEXT NOT NULL,
                temperature REAL,
                condition TEXT,
                humidity INTEGER,
                wind_speed REAL,
                alert_title TEXT,
                alert_description TEXT,
                alert_severity TEXT,
                alerts_unavailable INTEGER NOT NULL DEFAULT 0,
                fetched_at TEXT DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS stocks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                symbol TEXT NOT NULL,
                name TEXT,
                price REAL,
                change_percent REAL,
                fetched_at TEXT DEFAULT CURRENT_TIMESTAMP
            );

            CREATE TABLE IF NOT EXISTS watchlist (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                symbol TEXT UNIQUE NOT NULL,
                display_order INTEGER DEFAULT 0
            );

            -- Symbols the user removed, so headlines don't add them back
            CREATE TABLE IF NOT EXISTS dismissed_symbols (
                symbol TEXT PRIMARY KEY
            );

            CREATE INDEX IF NOT EXISTS idx_news_published ON news(published_at);
            CREATE INDEX IF NOT EXISTS idx_weather_location ON weather(location);
            CREATE INDEX IF NOT EXISTS idx_stocks_symbol ON stocks(symbol);
            "#,
        )?;

        // Databases created before these columns existed keep their old tables
        self.add_missing_column("news", "location", "TEXT")?;
        self.add_missing_column(
            "weather",
            "alerts_unavailable",
            "INTEGER NOT NULL DEFAULT 0",
        )
    }

    fn add_missing_column(&self, table: &str, column: &str, definition: &str) -> Result<()> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info(?1) WHERE name = ?2)",
            [table, column],
            |row| row.get(0),
        )?;
        if !exists {
            self.conn.execute(
                &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
                [],
            )?;
        }
        Ok(())
    }

    // === News Operations ===

    fn insert_news(&self, item: &NewsItem, fetched_at: DateTime<Utc>) -> Result<()> {
        self.conn.execute(
            "INSERT INTO news (headline, source, url, location, published_at, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                item.headline,
                item.source,
                item.url,
                item.location,
                item.published_at.to_rfc3339(),
                fetched_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Get the most recently stored batch of headlines, in the order the API sent them
    pub fn get_latest_news(&self, limit: usize) -> Result<Vec<NewsItem>> {
        self.query_news(
            "WHERE fetched_at = (SELECT fetched_at FROM news ORDER BY id DESC LIMIT 1)
             ORDER BY id LIMIT ?1",
            params![limit],
        )
    }

    /// Get stored headlines published in `[from, until)`, newest first
    pub fn get_news_between(
        &self,
        from: DateTime<Utc>,
        until: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<NewsItem>> {
        self.query_news(
            "WHERE published_at >= ?1 AND published_at < ?2
             ORDER BY published_at DESC LIMIT ?3",
            params![from.to_rfc3339(), until.to_rfc3339(), limit],
        )
    }

    fn query_news(&self, clause: &str, params: impl rusqlite::Params) -> Result<Vec<NewsItem>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT headline, source, url, location, published_at, fetched_at
             FROM news {clause}"
        ))?;

        let items = stmt
            .query_map(params, |row| {
                Ok(NewsItem {
                    headline: clean_text(&row.get::<_, String>(0)?),
                    source: clean_column(row, 1)?,
                    url: row.get(2)?,
                    location: clean_column(row, 3)?,
                    published_at: parse_datetime(row.get::<_, String>(4)?),
                    fetched_at: parse_datetime(row.get::<_, String>(5)?),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(items)
    }

    /// Atomically store a batch of headlines, replacing earlier copies of the same stories.
    /// Older stories are kept so past days can be browsed. The whole batch gets the first
    /// item's fetch time, which is how `get_latest_news` finds it again.
    pub fn store_news(&self, items: &[NewsItem]) -> Result<()> {
        let Some(fetched_at) = items.first().map(|item| item.fetched_at) else {
            return Ok(());
        };
        let tx = self.conn.unchecked_transaction()?;
        for item in items {
            tx.execute(
                "DELETE FROM news WHERE url = ?1 OR (?1 IS NULL AND headline = ?2)",
                params![item.url, item.headline],
            )?;
            self.insert_news(item, fetched_at)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Delete news older than the specified number of days
    pub fn prune_news_older_than_days(&self, days: u32) -> Result<()> {
        self.conn.execute(
            "DELETE FROM news WHERE published_at < strftime('%Y-%m-%dT%H:%M:%S+00:00', 'now', ?1)",
            [format!("-{} days", days)],
        )?;
        Ok(())
    }

    // === Weather Operations ===

    /// Insert or update weather for a location
    pub fn upsert_weather(&self, data: &WeatherData) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM weather WHERE location = ?1", [&data.location])?;
        tx.execute(
            "INSERT INTO weather (location, temperature, condition, humidity, wind_speed,
                                  alert_title, alert_description, alert_severity,
                                  alerts_unavailable, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                data.location,
                data.temperature,
                data.condition,
                data.humidity,
                data.wind_speed,
                data.alert_title,
                data.alert_description,
                data.alert_severity,
                data.alerts_unavailable,
                data.fetched_at.to_rfc3339(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Get weather for a location
    pub fn get_weather(&self, location: &str) -> Result<Option<WeatherData>> {
        let weather = self
            .conn
            .query_row(
                "SELECT location, temperature, condition, humidity, wind_speed,
                        alert_title, alert_description, alert_severity,
                        alerts_unavailable, fetched_at
                 FROM weather WHERE location = ?1 ORDER BY fetched_at DESC LIMIT 1",
                [location],
                |row| {
                    Ok(WeatherData {
                        location: clean_text(&row.get::<_, String>(0)?),
                        temperature: row.get(1)?,
                        condition: clean_column(row, 2)?,
                        humidity: row.get(3)?,
                        wind_speed: row.get(4)?,
                        alert_title: clean_column(row, 5)?,
                        alert_description: clean_column(row, 6)?,
                        alert_severity: clean_column(row, 7)?,
                        alerts_unavailable: row.get(8)?,
                        fetched_at: parse_datetime(row.get::<_, String>(9)?),
                    })
                },
            )
            .optional()?;
        Ok(weather)
    }

    // === Stock Operations ===

    /// Insert or update a stock
    pub fn upsert_stock(&self, data: &StockData) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM stocks WHERE symbol = ?1", [&data.symbol])?;
        tx.execute(
            "INSERT INTO stocks (symbol, name, price, change_percent, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                data.symbol,
                data.name,
                data.price,
                data.change_percent,
                data.fetched_at.to_rfc3339(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Get all stocks in watchlist
    pub fn get_watchlist_stocks(&self) -> Result<Vec<StockData>> {
        let mut stmt = self.conn.prepare(
            "SELECT s.symbol, s.name, s.price, s.change_percent, s.fetched_at
             FROM stocks s
             INNER JOIN watchlist w ON s.symbol = w.symbol
             ORDER BY w.display_order",
        )?;

        let items = stmt
            .query_map([], |row| {
                Ok(StockData {
                    symbol: row.get(0)?,
                    name: clean_column(row, 1)?,
                    price: row.get(2)?,
                    change_percent: row.get(3)?,
                    fetched_at: parse_datetime(row.get::<_, String>(4)?),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(items)
    }

    // === Watchlist Operations ===

    /// Get watchlist symbols in display order
    pub fn get_watchlist(&self) -> Result<Vec<String>> {
        self.query_symbols("SELECT symbol FROM watchlist ORDER BY display_order")
    }

    fn query_symbols(&self, sql: &str) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare(sql)?;
        let symbols = stmt
            .query_map([], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(symbols)
    }

    /// Add symbol to watchlist
    pub fn add_to_watchlist(&self, symbol: &str) -> Result<()> {
        let max_order: i32 = self.conn.query_row(
            "SELECT COALESCE(MAX(display_order), -1) FROM watchlist",
            [],
            |row| row.get(0),
        )?;

        self.conn.execute(
            "INSERT OR IGNORE INTO watchlist (symbol, display_order) VALUES (?1, ?2)",
            params![symbol, max_order + 1],
        )?;
        Ok(())
    }

    /// Atomically replace the watchlist. Returns every symbol removed so far, which is
    /// remembered.
    pub fn set_watchlist(&self, symbols: &[String]) -> Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT OR IGNORE INTO dismissed_symbols SELECT symbol FROM watchlist",
            [],
        )?;
        tx.execute("DELETE FROM watchlist", [])?;
        for symbol in symbols {
            tx.execute("DELETE FROM dismissed_symbols WHERE symbol = ?1", [symbol])?;
            self.add_to_watchlist(symbol)?;
        }
        let dismissed = self.get_dismissed_symbols()?;
        tx.commit()?;
        Ok(dismissed)
    }

    /// Get symbols the user removed from the watchlist
    pub fn get_dismissed_symbols(&self) -> Result<Vec<String>> {
        self.query_symbols("SELECT symbol FROM dismissed_symbols ORDER BY symbol")
    }
}

/// Read a nullable text column that came from a remote API
fn clean_column(row: &rusqlite::Row, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(row
        .get::<_, Option<String>>(index)?
        .map(|text| clean_text(&text)))
}

/// Parse RFC3339 datetime string
///
/// Falls back to the UNIX epoch, so a corrupted record is shown as very old.
fn parse_datetime(s: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or(DateTime::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{
        create_test_news_item, create_test_stock_data, create_test_weather_data,
    };
    use chrono::Duration;

    fn headlines(db: &Database) -> Vec<String> {
        let news = db.get_latest_news(10).unwrap();
        news.into_iter().map(|n| n.headline).collect()
    }

    fn news_aged(headline: &str, age: Duration) -> NewsItem {
        NewsItem {
            published_at: Utc::now() - age,
            ..create_test_news_item(headline)
        }
    }

    #[test]
    fn new_database_is_empty() {
        let db = Database::in_memory().unwrap();
        assert!(db.get_latest_news(10).unwrap().is_empty());
        assert!(db.get_weather("New York").unwrap().is_none());
        assert!(db.get_watchlist().unwrap().is_empty());
        assert!(db.get_watchlist_stocks().unwrap().is_empty());
    }

    // === News ===

    #[test]
    fn news_round_trips_all_fields() {
        let db = Database::in_memory().unwrap();
        let item = NewsItem {
            location: Some("New York".to_string()),
            ..news_aged("Breaking News", Duration::hours(3))
        };
        db.store_news(std::slice::from_ref(&item)).unwrap();

        let stored = &db.get_latest_news(1).unwrap()[0];
        assert_eq!(stored.headline, item.headline);
        assert_eq!(stored.source, item.source);
        assert_eq!(stored.url, item.url);
        assert_eq!(stored.location, item.location);
        assert_eq!(stored.published_at, item.published_at);
        assert_eq!(stored.fetched_at, item.fetched_at);
    }

    #[test]
    fn news_round_trips_null_fields() {
        let db = Database::in_memory().unwrap();
        db.store_news(&[NewsItem {
            source: None,
            url: None,
            location: None,
            ..create_test_news_item("Minimal")
        }])
        .unwrap();

        let stored = &db.get_latest_news(1).unwrap()[0];
        assert!(stored.source.is_none());
        assert!(stored.url.is_none());
        assert!(stored.location.is_none());
    }

    fn batch(items: &[(&str, Duration)]) -> Vec<NewsItem> {
        items
            .iter()
            .map(|(headline, age)| NewsItem {
                url: Some(format!("https://example.com/{headline}")),
                ..news_aged(headline, *age)
            })
            .collect()
    }

    #[test]
    fn latest_news_is_the_last_batch_in_api_order() {
        let db = Database::in_memory().unwrap();
        db.store_news(&batch(&[("yesterday", Duration::days(1))]))
            .unwrap();
        db.store_news(&batch(&[
            ("lead", Duration::hours(5)),
            ("second", Duration::hours(1)),
            ("third", Duration::hours(3)),
        ]))
        .unwrap();

        assert_eq!(headlines(&db), ["lead", "second", "third"]);
        assert_eq!(db.get_latest_news(2).unwrap().len(), 2);
    }

    #[test]
    fn earlier_stories_stay_available_by_publication_time() {
        let db = Database::in_memory().unwrap();
        db.store_news(&batch(&[
            ("old", Duration::hours(30)),
            ("older", Duration::hours(40)),
        ]))
        .unwrap();
        db.store_news(&batch(&[
            ("new", Duration::hours(1)),
            ("old", Duration::hours(30)),
        ]))
        .unwrap();

        let now = Utc::now();
        let day: Vec<_> = db
            .get_news_between(now - Duration::hours(48), now - Duration::hours(24), 10)
            .unwrap()
            .into_iter()
            .map(|n| n.headline)
            .collect();
        // "old" was fetched twice but is stored once
        assert_eq!(day, ["old", "older"]);
    }

    #[test]
    fn storing_news_leaves_other_tables() {
        let db = Database::in_memory().unwrap();
        db.upsert_weather(&create_test_weather_data("Boston"))
            .unwrap();
        db.add_to_watchlist("SPY").unwrap();

        db.store_news(&[create_test_news_item("after")]).unwrap();

        assert!(db.get_weather("Boston").unwrap().is_some());
        assert_eq!(db.get_watchlist().unwrap(), ["SPY"]);
    }

    /// Rows stored by earlier versions were not cleaned on the way in
    #[test]
    fn stored_control_characters_are_removed_on_read() {
        let db = Database::in_memory().unwrap();
        db.store_news(&[create_test_news_item("a\u{1b}[2Jb")])
            .unwrap();
        assert_eq!(headlines(&db), ["a [2Jb"]);

        db.upsert_weather(&WeatherData {
            condition: Some("Snow\u{1b}[2J".to_string()),
            ..create_test_weather_data("Boston")
        })
        .unwrap();
        let weather = db.get_weather("Boston").unwrap().unwrap();
        assert_eq!(weather.condition.as_deref(), Some("Snow [2J"));
    }

    #[test]
    fn prune_removes_only_news_past_the_cutoff() {
        let db = Database::in_memory().unwrap();
        let cutoff = Duration::days(7);
        for (headline, age) in [
            ("inside", cutoff - Duration::minutes(1)),
            ("outside", cutoff + Duration::minutes(1)),
        ] {
            db.store_news(&batch(&[(headline, age)])).unwrap();
        }

        db.prune_news_older_than_days(7).unwrap();

        let now = Utc::now();
        let kept = db.get_news_between(now - Duration::days(30), now, 10);
        let kept: Vec<_> = kept.unwrap().into_iter().map(|n| n.headline).collect();
        assert_eq!(kept, ["inside"]);
    }

    /// Databases created by earlier versions still hold this table, referencing `news`
    #[test]
    fn store_news_works_with_legacy_mentions_table() {
        let db = Database::in_memory().unwrap();
        db.store_news(&[create_test_news_item("before")]).unwrap();
        db.execute_batch(
            "CREATE TABLE news_stock_mentions (
                     id INTEGER PRIMARY KEY AUTOINCREMENT,
                     news_id INTEGER NOT NULL,
                     symbol TEXT NOT NULL,
                     FOREIGN KEY (news_id) REFERENCES news(id) ON DELETE CASCADE
                 );
                 INSERT INTO news_stock_mentions (news_id, symbol)
                     SELECT id, 'AAPL' FROM news;",
        )
        .unwrap();

        db.store_news(&[create_test_news_item("after")]).unwrap();
        assert_eq!(headlines(&db), ["after"]);
    }

    /// `news.location` was added on 8 December 2025, and `alerts_unavailable` later
    #[test]
    fn tables_from_earlier_versions_are_upgraded() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE news (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 headline TEXT NOT NULL,
                 source TEXT,
                 description TEXT,
                 url TEXT,
                 published_at TEXT NOT NULL,
                 fetched_at TEXT DEFAULT CURRENT_TIMESTAMP
             );
             CREATE TABLE weather (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 location TEXT NOT NULL,
                 temperature REAL,
                 condition TEXT,
                 humidity INTEGER,
                 wind_speed REAL,
                 alert_title TEXT,
                 alert_description TEXT,
                 alert_severity TEXT,
                 fetched_at TEXT DEFAULT CURRENT_TIMESTAMP
             );
             INSERT INTO weather (location, fetched_at)
                 VALUES ('Miami, FL', '2025-12-01T00:00:00+00:00');",
        )
        .unwrap();
        let db = Database::from_connection(conn).unwrap();
        db.store_news(&[NewsItem {
            location: Some("Miami, FL".to_string()),
            ..create_test_news_item("story")
        }])
        .unwrap();
        assert_eq!(
            db.get_latest_news(1).unwrap()[0].location.as_deref(),
            Some("Miami, FL")
        );
        let weather = db.get_weather("Miami, FL").unwrap().unwrap();
        assert!(!weather.alerts_unavailable);
    }

    #[test]
    fn a_damaged_file_is_reported_with_its_path_and_a_remedy() {
        let path = std::env::temp_dir().join(format!("damaged-{}.db", std::process::id()));
        std::fs::write(
            &path,
            "this is not a database, but it is long enough to be read",
        )
        .unwrap();
        let error = Database::open(&path).err().unwrap();
        std::fs::remove_file(&path).unwrap();

        let message = error.to_string();
        assert!(message.contains("damaged-"), "{message}");
        assert!(message.contains("move or delete it"), "{message}");
    }

    #[test]
    fn a_failed_batch_stores_nothing() {
        let db = Database::in_memory().unwrap();
        db.store_news(&[create_test_news_item("kept")]).unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON news WHEN NEW.headline = 'bad'
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();

        // Both share the stored story's URL, so the first one replaces it
        let batch = ["good", "bad"].map(create_test_news_item);
        assert!(db.store_news(&batch).is_err());
        assert_eq!(headlines(&db), ["kept"]);
    }

    #[test]
    fn a_story_is_recognised_by_url_or_else_by_headline() {
        for (first, second, stored) in [
            (("a", Some("1")), ("b", Some("1")), 1),
            (("a", Some("1")), ("a", Some("2")), 2),
            (("a", None), ("a", None), 1),
            (("a", None), ("b", None), 2),
        ] {
            let db = Database::in_memory().unwrap();
            for (headline, url) in [first, second] {
                db.store_news(&[NewsItem {
                    url: url.map(str::to_string),
                    ..create_test_news_item(headline)
                }])
                .unwrap();
            }
            let now = Utc::now();
            let news = db
                .get_news_between(now - Duration::days(1), now + Duration::days(1), 10)
                .unwrap();
            assert_eq!(news.len(), stored, "{first:?} then {second:?}");
        }
    }

    #[test]
    fn a_day_includes_its_start_but_not_its_end() {
        let db = Database::in_memory().unwrap();
        let start = Utc::now() - Duration::days(2);
        let end = start + Duration::days(1);
        for (headline, published_at) in [
            ("before", start - Duration::seconds(1)),
            ("start", start),
            ("end", end),
        ] {
            db.store_news(&[NewsItem {
                published_at,
                url: None,
                ..create_test_news_item(headline)
            }])
            .unwrap();
        }
        let news = db.get_news_between(start, end, 10).unwrap();
        let headlines: Vec<_> = news.iter().map(|n| n.headline.as_str()).collect();
        assert_eq!(headlines, ["start"]);
    }

    // === Weather ===

    #[test]
    fn weather_round_trips_all_fields() {
        let db = Database::in_memory().unwrap();
        let data = WeatherData {
            alert_title: Some("Wind Advisory".to_string()),
            alert_description: Some("High winds expected".to_string()),
            alert_severity: Some("moderate".to_string()),
            alerts_unavailable: true,
            ..create_test_weather_data("San Francisco")
        };
        db.upsert_weather(&data).unwrap();

        let stored = db.get_weather("San Francisco").unwrap().unwrap();
        assert_eq!(stored.location, data.location);
        assert_eq!(stored.temperature, data.temperature);
        assert_eq!(stored.condition, data.condition);
        assert_eq!(stored.humidity, data.humidity);
        assert_eq!(stored.wind_speed, data.wind_speed);
        assert_eq!(stored.alert_title, data.alert_title);
        assert_eq!(stored.alert_description, data.alert_description);
        assert_eq!(stored.alert_severity, data.alert_severity);
        assert_eq!(stored.alerts_unavailable, data.alerts_unavailable);
        assert_eq!(stored.fetched_at, data.fetched_at);
    }

    #[test]
    fn upsert_weather_replaces_only_the_same_location() {
        let db = Database::in_memory().unwrap();
        db.upsert_weather(&create_test_weather_data("Chicago"))
            .unwrap();
        db.upsert_weather(&create_test_weather_data("Miami"))
            .unwrap();
        db.upsert_weather(&WeatherData {
            temperature: Some(55.0),
            // Older timestamp: a leftover first row would win the ORDER BY
            fetched_at: Utc::now() - Duration::hours(1),
            ..create_test_weather_data("Chicago")
        })
        .unwrap();

        let temperature = |loc| db.get_weather(loc).unwrap().unwrap().temperature;
        assert_eq!(temperature("Chicago"), Some(55.0));
        assert_eq!(temperature("Miami"), Some(72.5));
    }

    // === Stocks and watchlist ===

    #[test]
    fn stock_round_trips_all_fields() {
        let db = Database::in_memory().unwrap();
        let data = StockData {
            change_percent: Some(-5.25),
            ..create_test_stock_data("TSLA")
        };
        db.add_to_watchlist("TSLA").unwrap();
        db.upsert_stock(&data).unwrap();

        let stored = &db.get_watchlist_stocks().unwrap()[0];
        assert_eq!(stored.symbol, data.symbol);
        assert_eq!(stored.name, data.name);
        assert_eq!(stored.price, data.price);
        assert_eq!(stored.change_percent, data.change_percent);
        assert_eq!(stored.fetched_at, data.fetched_at);
    }

    #[test]
    fn upsert_stock_replaces_existing_row() {
        let db = Database::in_memory().unwrap();
        db.add_to_watchlist("MSFT").unwrap();
        db.upsert_stock(&create_test_stock_data("MSFT")).unwrap();
        db.upsert_stock(&StockData {
            price: Some(405.0),
            ..create_test_stock_data("MSFT")
        })
        .unwrap();

        let stocks = db.get_watchlist_stocks().unwrap();
        assert_eq!(stocks.len(), 1);
        assert_eq!(stocks[0].price, Some(405.0));
    }

    #[test]
    fn watchlist_stocks_are_filtered_and_in_watchlist_order() {
        let db = Database::in_memory().unwrap();
        for symbol in ["SPY", "QQQ", "DIA", "GOOGL"] {
            db.upsert_stock(&create_test_stock_data(symbol)).unwrap();
        }
        for symbol in ["QQQ", "SPY", "DIA"] {
            db.add_to_watchlist(symbol).unwrap();
        }

        let stocks = db.get_watchlist_stocks().unwrap();
        let symbols: Vec<_> = stocks.iter().map(|s| s.symbol.as_str()).collect();
        assert_eq!(symbols, ["QQQ", "SPY", "DIA"]);
    }

    #[test]
    fn watchlist_ignores_duplicates() {
        let db = Database::in_memory().unwrap();
        for symbol in ["AAPL", "GOOGL", "MSFT", "AAPL"] {
            db.add_to_watchlist(symbol).unwrap();
        }
        assert_eq!(db.get_watchlist().unwrap(), ["AAPL", "GOOGL", "MSFT"]);
    }

    #[test]
    fn set_watchlist_tracks_removed_symbols() {
        let db = Database::in_memory().unwrap();
        let set = |symbols: &[&str]| {
            let symbols: Vec<_> = symbols.iter().map(|s| s.to_string()).collect();
            db.set_watchlist(&symbols).unwrap();
        };
        set(&["AAPL", "MSFT"]);
        assert!(db.get_dismissed_symbols().unwrap().is_empty());

        set(&["TSLA", "MSFT"]);
        assert_eq!(db.get_watchlist().unwrap(), ["TSLA", "MSFT"]);
        assert_eq!(db.get_dismissed_symbols().unwrap(), ["AAPL"]);

        set(&["AAPL"]);
        assert_eq!(db.get_dismissed_symbols().unwrap(), ["MSFT", "TSLA"]);
    }

    #[test]
    fn failed_watchlist_update_changes_nothing() {
        let db = Database::in_memory().unwrap();
        db.add_to_watchlist("AAPL").unwrap();
        db.execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON watchlist WHEN NEW.symbol = 'BAD'
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();

        let result = db.set_watchlist(&["MSFT".to_string(), "BAD".to_string()]);

        assert!(result.is_err());
        assert_eq!(db.get_watchlist().unwrap(), ["AAPL"]);
        assert!(db.get_dismissed_symbols().unwrap().is_empty());
    }

    #[test]
    fn corrupted_timestamp_falls_back_to_epoch() {
        assert_eq!(
            parse_datetime("not a date".to_string()),
            DateTime::UNIX_EPOCH
        );
    }
}
