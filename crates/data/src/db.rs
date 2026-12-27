//! SQLite database operations

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection};
use std::path::Path;

use super::models::{NewsItem, StockData, WeatherData};

/// Database wrapper
pub struct Database {
    conn: Connection,
}

impl Database {
    /// Open or create database at the given path
    pub fn open(path: &Path) -> Result<Self> {
        Self::from_connection(
            Connection::open(path)
                .with_context(|| format!("Failed to open database at {:?}", path))?,
        )
    }

    /// Create an in-memory database (for testing)
    pub fn in_memory() -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?)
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
                description TEXT,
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

            CREATE INDEX IF NOT EXISTS idx_news_published ON news(published_at);
            CREATE INDEX IF NOT EXISTS idx_weather_location ON weather(location);
            CREATE INDEX IF NOT EXISTS idx_stocks_symbol ON stocks(symbol);
            "#,
        )?;
        Ok(())
    }

    // === News Operations ===

    /// Insert a news item
    pub fn insert_news(&self, item: &NewsItem) -> Result<()> {
        self.conn.execute(
            "INSERT INTO news (headline, source, description, url, location, published_at, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                item.headline,
                item.source,
                item.description,
                item.url,
                item.location,
                item.published_at.to_rfc3339(),
                item.fetched_at.to_rfc3339(),
            ],
        )?;
        Ok(())
    }

    /// Get recent news items
    pub fn get_news(&self, limit: usize) -> Result<Vec<NewsItem>> {
        let mut stmt = self.conn.prepare(
            "SELECT headline, source, description, url, location, published_at, fetched_at
             FROM news ORDER BY published_at DESC LIMIT ?1",
        )?;

        let items = stmt
            .query_map([limit], |row| {
                Ok(NewsItem {
                    headline: row.get(0)?,
                    source: row.get(1)?,
                    description: row.get(2)?,
                    url: row.get(3)?,
                    location: row.get(4)?,
                    published_at: parse_datetime(row.get::<_, String>(5)?),
                    fetched_at: parse_datetime(row.get::<_, String>(6)?),
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        Ok(items)
    }

    /// Atomically replace all news items (clear + insert in a transaction)
    pub fn replace_news(&self, items: &[NewsItem]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM news", [])?;
        for item in items {
            self.insert_news(item)?;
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
                                  alert_title, alert_description, alert_severity, fetched_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                data.location,
                data.temperature,
                data.condition,
                data.humidity,
                data.wind_speed,
                data.alert_title,
                data.alert_description,
                data.alert_severity,
                data.fetched_at.to_rfc3339(),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Get weather for a location
    pub fn get_weather(&self, location: &str) -> Result<Option<WeatherData>> {
        let mut stmt = self.conn.prepare(
            "SELECT location, temperature, condition, humidity, wind_speed,
                    alert_title, alert_description, alert_severity, fetched_at
             FROM weather WHERE location = ?1 ORDER BY fetched_at DESC LIMIT 1",
        )?;

        let mut rows = stmt.query([location])?;
        if let Some(row) = rows.next()? {
            Ok(Some(WeatherData {
                location: row.get(0)?,
                temperature: row.get(1)?,
                condition: row.get(2)?,
                humidity: row.get(3)?,
                wind_speed: row.get(4)?,
                alert_title: row.get(5)?,
                alert_description: row.get(6)?,
                alert_severity: row.get(7)?,
                fetched_at: parse_datetime(row.get::<_, String>(8)?),
            }))
        } else {
            Ok(None)
        }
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
                    name: row.get(1)?,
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
        let mut stmt = self
            .conn
            .prepare("SELECT symbol FROM watchlist ORDER BY display_order")?;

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

    /// Remove symbol from watchlist
    pub fn remove_from_watchlist(&self, symbol: &str) -> Result<()> {
        self.conn
            .execute("DELETE FROM watchlist WHERE symbol = ?1", [symbol])?;
        Ok(())
    }
}

/// Parse RFC3339 datetime string
///
/// Falls back to UNIX epoch if parsing fails, ensuring corrupted records are treated
/// as stale and will be refreshed on the next fetch cycle.
fn parse_datetime(s: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&s)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|e| {
            eprintln!("Warning: corrupted timestamp '{}': {} - using epoch", s, e);
            DateTime::UNIX_EPOCH
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_helpers::{
        create_test_news_item, create_test_stock_data, create_test_weather_data,
    };
    use chrono::Duration;

    fn headlines(db: &Database) -> Vec<String> {
        let news = db.get_news(10).unwrap();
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
        assert!(db.get_news(10).unwrap().is_empty());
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
        db.insert_news(&item).unwrap();

        let stored = &db.get_news(1).unwrap()[0];
        assert_eq!(stored.headline, item.headline);
        assert_eq!(stored.source, item.source);
        assert_eq!(stored.description, item.description);
        assert_eq!(stored.url, item.url);
        assert_eq!(stored.location, item.location);
        assert_eq!(stored.published_at, item.published_at);
        assert_eq!(stored.fetched_at, item.fetched_at);
    }

    #[test]
    fn news_round_trips_null_fields() {
        let db = Database::in_memory().unwrap();
        db.insert_news(&NewsItem {
            source: None,
            description: None,
            url: None,
            location: None,
            ..create_test_news_item("Minimal")
        })
        .unwrap();

        let stored = &db.get_news(1).unwrap()[0];
        assert!(stored.source.is_none());
        assert!(stored.description.is_none());
        assert!(stored.url.is_none());
        assert!(stored.location.is_none());
    }

    #[test]
    fn news_is_newest_first_and_limited() {
        let db = Database::in_memory().unwrap();
        db.insert_news(&news_aged("old", Duration::hours(2)))
            .unwrap();
        db.insert_news(&news_aged("new", Duration::zero())).unwrap();
        db.insert_news(&news_aged("middle", Duration::hours(1)))
            .unwrap();

        assert_eq!(headlines(&db), ["new", "middle", "old"]);
        assert_eq!(db.get_news(2).unwrap().len(), 2);
    }

    #[test]
    fn replace_news_swaps_items_and_leaves_other_tables() {
        let db = Database::in_memory().unwrap();
        db.insert_news(&create_test_news_item("before")).unwrap();
        db.upsert_weather(&create_test_weather_data("Boston"))
            .unwrap();
        db.add_to_watchlist("SPY").unwrap();

        db.replace_news(&[create_test_news_item("after")]).unwrap();

        assert_eq!(headlines(&db), ["after"]);
        assert!(db.get_weather("Boston").unwrap().is_some());
        assert_eq!(db.get_watchlist().unwrap(), ["SPY"]);
    }

    #[test]
    fn prune_removes_only_news_past_the_cutoff() {
        let db = Database::in_memory().unwrap();
        let cutoff = Duration::days(7);
        db.insert_news(&news_aged("inside", cutoff - Duration::minutes(1)))
            .unwrap();
        db.insert_news(&news_aged("outside", cutoff + Duration::minutes(1)))
            .unwrap();

        db.prune_news_older_than_days(7).unwrap();

        assert_eq!(headlines(&db), ["inside"]);
    }

    /// Databases created by earlier versions still hold this table, referencing `news`
    #[test]
    fn replace_news_works_with_legacy_mentions_table() {
        let db = Database::in_memory().unwrap();
        db.insert_news(&create_test_news_item("before")).unwrap();
        db.conn
            .execute_batch(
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

        db.replace_news(&[create_test_news_item("after")]).unwrap();
        assert_eq!(headlines(&db), ["after"]);
    }

    // === Weather ===

    #[test]
    fn weather_round_trips_all_fields() {
        let db = Database::in_memory().unwrap();
        let data = WeatherData {
            alert_title: Some("Wind Advisory".to_string()),
            alert_description: Some("High winds expected".to_string()),
            alert_severity: Some("moderate".to_string()),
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
    fn watchlist_ignores_duplicates_and_readds_at_end() {
        let db = Database::in_memory().unwrap();
        for symbol in ["AAPL", "GOOGL", "MSFT", "AAPL"] {
            db.add_to_watchlist(symbol).unwrap();
        }
        assert_eq!(db.get_watchlist().unwrap(), ["AAPL", "GOOGL", "MSFT"]);

        db.remove_from_watchlist("NOT_THERE").unwrap();
        db.remove_from_watchlist("AAPL").unwrap();
        assert_eq!(db.get_watchlist().unwrap(), ["GOOGL", "MSFT"]);

        db.add_to_watchlist("AAPL").unwrap();
        assert_eq!(db.get_watchlist().unwrap(), ["GOOGL", "MSFT", "AAPL"]);
    }

    #[test]
    fn corrupted_timestamp_falls_back_to_epoch() {
        assert_eq!(
            parse_datetime("not a date".to_string()),
            DateTime::UNIX_EPOCH
        );
    }
}
