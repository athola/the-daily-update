//! SQLite database operations

use anyhow::{Context, Result};
use jiff::{tz::Offset, SignedDuration, Timestamp};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use std::collections::HashMap;
use std::path::Path;

use super::models::{
    clean_text, Alert, Alerts, NewsItem, Project, Snapshot, StockData, Watchlist, WeatherData,
    MAX_TAGS,
};

/// A change in popularity over less time than this is mostly noise
const MIN_SNAPSHOT_AGE: SignedDuration = SignedDuration::from_mins(30);

/// Separates tags in their column. `clean_text` removes it from the tags themselves.
const TAG_SEPARATOR: &str = "\n";

/// Lets a later version recognise what wrote a database. Raise it when old versions could
/// not use the new tables.
const SCHEMA_VERSION: u32 = 1;

/// Database wrapper
pub struct Database {
    conn: Connection,
}

/// Picks the latest batch of each connector, in the order it was sent
const LATEST: &str = "WHERE (connector, fetched_at) IN (SELECT connector, fetched_at FROM batches)
    ORDER BY id";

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

            -- When each connector last answered. Its latest stories were stored then, if any.
            CREATE TABLE IF NOT EXISTS batches (
                connector TEXT PRIMARY KEY,
                fetched_at TEXT NOT NULL
            );

            -- How popular each story was at each fetch, to see which ones are taking off
            CREATE TABLE IF NOT EXISTS observations (
                connector TEXT NOT NULL,
                story_id TEXT NOT NULL,
                observed_at TEXT NOT NULL,
                score INTEGER,
                comments INTEGER,
                PRIMARY KEY (connector, story_id, observed_at)
            ) WITHOUT ROWID;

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

            -- GitHub projects of a user, most recently changed first
            CREATE TABLE IF NOT EXISTS projects (
                id INTEGER PRIMARY KEY,
                owner TEXT NOT NULL,
                name TEXT NOT NULL,
                words TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_news_published ON news(published_at);
            CREATE INDEX IF NOT EXISTS idx_weather_location ON weather(location);
            CREATE INDEX IF NOT EXISTS idx_stocks_symbol ON stocks(symbol);
            "#,
        )?;

        // Databases created before these columns existed keep their old tables
        self.add_missing_column("news", "location", "TEXT")?;
        // Until connectors existed, all news came from NewsAPI
        self.add_missing_column("news", "connector", "TEXT NOT NULL DEFAULT 'newsapi'")?;
        self.add_missing_column("news", "story_id", "TEXT")?;
        self.add_missing_column("news", "tags", "TEXT NOT NULL DEFAULT ''")?;
        self.add_missing_column("news", "score", "INTEGER")?;
        self.add_missing_column("news", "comments", "INTEGER")?;
        self.add_missing_column("news", "dated", "INTEGER NOT NULL DEFAULT 1")?;
        self.conn.execute_batch(
            "UPDATE news SET story_id = COALESCE(url, headline) WHERE story_id IS NULL;
             CREATE INDEX IF NOT EXISTS idx_news_story ON news(connector, story_id);
             -- An older version stores news without a batch
             INSERT INTO batches (connector, fetched_at)
                 SELECT connector, fetched_at FROM news
                 WHERE id IN (SELECT MAX(id) FROM news GROUP BY connector)
                 ON CONFLICT (connector) DO UPDATE SET fetched_at = excluded.fetched_at
                     WHERE excluded.fetched_at > batches.fetched_at;",
        )?;
        let version: u32 = self
            .conn
            .pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < SCHEMA_VERSION {
            self.conn
                .pragma_update(None, "user_version", SCHEMA_VERSION)?;
        }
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

    /// Start a change. The write lock is taken at once: this app and the one behind the phone
    /// page share the file, and SQLite waits for a lock only if nothing was read before.
    fn change(&self) -> rusqlite::Result<Transaction<'_>> {
        Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
    }

    // === News Operations ===

    /// Get the latest batch of each connector, in the order the source sent it
    pub fn get_latest_news(&self) -> Result<Vec<NewsItem>> {
        self.query_news(LATEST, [])
    }

    /// Get stored headlines published in `[from, until)`, newest first
    pub fn get_news_between(
        &self,
        from: Timestamp,
        until: Timestamp,
        limit: usize,
    ) -> Result<Vec<NewsItem>> {
        self.query_news(
            "WHERE published_at >= ?1 AND published_at < ?2
             ORDER BY published_at DESC LIMIT ?3",
            params![stored_time(from), stored_time(until), limit],
        )
    }

    fn query_news(&self, clause: &str, params: impl rusqlite::Params) -> Result<Vec<NewsItem>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT headline, source, url, location, published_at, fetched_at,
                    connector, story_id, tags, score, comments, dated
             FROM news {clause}"
        ))?;

        let mut items = stmt
            .query_map(params, |row| {
                Ok(NewsItem {
                    headline: clean_text(&row.get::<_, String>(0)?),
                    source: clean_column(row, 1)?,
                    url: row.get(2)?,
                    location: clean_column(row, 3)?,
                    published_at: parse_datetime(row.get::<_, String>(4)?),
                    fetched_at: parse_datetime(row.get::<_, String>(5)?),
                    connector: row.get(6)?,
                    id: row.get(7)?,
                    tags: row
                        .get::<_, String>(8)?
                        .split(TAG_SEPARATOR)
                        .map(clean_text)
                        .filter(|tag| !tag.is_empty())
                        .take(MAX_TAGS)
                        .collect(),
                    score: row.get(9)?,
                    comments: row.get(10)?,
                    dated: row.get(11)?,
                    earlier: None,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;

        for item in &mut items {
            item.earlier = self.snapshot_before(item)?;
        }
        Ok(items)
    }

    /// How popular a story was at the last fetch that is long enough ago to compare with
    fn snapshot_before(&self, item: &NewsItem) -> Result<Option<Snapshot>> {
        let latest = item.fetched_at - MIN_SNAPSHOT_AGE;
        let mut stmt = self.conn.prepare_cached(
            "SELECT observed_at, score, comments FROM observations
             WHERE connector = ?1 AND story_id = ?2 AND observed_at <= ?3
             ORDER BY observed_at DESC LIMIT 1",
        )?;
        let snapshot = stmt
            .query_row(
                params![item.connector, item.id, stored_time(latest)],
                |row| {
                    Ok(Snapshot {
                        at: parse_datetime(row.get(0)?),
                        score: row.get(1)?,
                        comments: row.get(2)?,
                    })
                },
            )
            .optional()?;
        Ok(snapshot)
    }

    /// Atomically store one connector's batch, replacing its earlier copies of the same
    /// stories. Older stories are kept so past days can be browsed. The whole batch gets
    /// the first item's fetch time, which is how `get_latest_news` finds it again.
    ///
    /// Returns the batch with what earlier fetches add: how popular each story was, and
    /// when an undated one first appeared.
    pub fn store_news(&self, items: &[NewsItem]) -> Result<Vec<NewsItem>> {
        let Some(fetched_at) = items.first().map(|item| item.fetched_at) else {
            return Ok(Vec::new());
        };
        let tx = self.change()?;
        let mut stored = Vec::with_capacity(items.len());
        for item in items {
            let mut item = NewsItem {
                fetched_at,
                ..item.clone()
            };
            if !item.dated {
                if let Some(first_seen) = self.publication_time(&item)? {
                    item.published_at = first_seen;
                }
            }
            tx.execute(
                "DELETE FROM news WHERE connector = ?1 AND story_id = ?2",
                [&item.connector, &item.id],
            )?;
            self.insert_news(&item)?;
            self.set_batch_time(&item.connector, fetched_at)?;
            item.earlier = self.snapshot_before(&item)?;
            if item.score.is_some() || item.comments.is_some() {
                tx.execute(
                    "INSERT OR REPLACE INTO observations
                         (connector, story_id, observed_at, score, comments)
                     VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![
                        item.connector,
                        item.id,
                        stored_time(fetched_at),
                        item.score,
                        item.comments
                    ],
                )?;
            }
            stored.push(item);
        }
        tx.commit()?;
        Ok(stored)
    }

    /// Note when a connector last answered. Without stories of that time it has none now,
    /// but its earlier ones can still be browsed.
    pub fn set_batch_time(&self, connector: &str, fetched_at: Timestamp) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO batches (connector, fetched_at) VALUES (?1, ?2)",
            [connector, &stored_time(fetched_at)],
        )?;
        Ok(())
    }

    /// When each connector last answered, whether or not it had stories
    pub fn get_batch_times(&self) -> Result<HashMap<String, Timestamp>> {
        let mut statement = self
            .conn
            .prepare("SELECT connector, fetched_at FROM batches")?;
        let times =
            statement.query_map([], |row| Ok((row.get(0)?, parse_datetime(row.get(1)?))))?;
        Ok(times.collect::<rusqlite::Result<_>>()?)
    }

    fn publication_time(&self, item: &NewsItem) -> Result<Option<Timestamp>> {
        let stored = self
            .conn
            .query_row(
                "SELECT published_at FROM news WHERE connector = ?1 AND story_id = ?2",
                [&item.connector, &item.id],
                |row| row.get(0),
            )
            .optional()?;
        Ok(stored.map(parse_datetime))
    }

    fn insert_news(&self, item: &NewsItem) -> Result<()> {
        self.conn.execute(
            "INSERT INTO news (headline, source, url, location, published_at, fetched_at,
                               connector, story_id, tags, score, comments, dated)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                item.headline,
                item.source,
                item.url,
                item.location,
                stored_time(item.published_at),
                stored_time(item.fetched_at),
                item.connector,
                item.id,
                item.tags.join(TAG_SEPARATOR),
                item.score,
                item.comments,
                item.dated,
            ],
        )?;
        Ok(())
    }

    /// Delete news older than the specified number of days, and observations by when they
    /// were made. News counts from its publication. Undated stories, and the latest ones of
    /// each connector, count from when they were last sent: a blog can be slow, and its
    /// stories are all there is to show if it cannot be reached.
    pub fn prune_news_older_than_days(&self, days: u32) -> Result<()> {
        // While an undated story is still sent, only its row knows when it was first seen
        let last_needed = "CASE
            WHEN dated AND (connector, fetched_at) NOT IN
                (SELECT connector, fetched_at FROM batches)
            THEN MIN(published_at, fetched_at)
            ELSE fetched_at END";
        for (table, time) in [("news", last_needed), ("observations", "observed_at")] {
            self.conn.execute(
                &format!(
                    "DELETE FROM {table}
                     WHERE {time} < strftime('%Y-%m-%dT%H:%M:%S+00:00', 'now', ?1)"
                ),
                [format!("-{} days", days)],
            )?;
        }
        Ok(())
    }

    // === Weather Operations ===

    /// Insert or update weather for a location
    pub fn upsert_weather(&self, data: &WeatherData) -> Result<()> {
        let alert = data.alerts.active();
        let tx = self.change()?;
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
                alert.map(|alert| &alert.title),
                alert.map(|alert| &alert.description),
                alert.map(|alert| &alert.severity),
                data.alerts == Alerts::Unknown,
                stored_time(data.fetched_at),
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
                    let alerts = match clean_column(row, 5)? {
                        Some(title) => Alerts::Active(Alert {
                            title,
                            description: clean_column(row, 6)?.unwrap_or_default(),
                            severity: clean_column(row, 7)?.unwrap_or_default(),
                        }),
                        None if row.get(8)? => Alerts::Unknown,
                        None => Alerts::None,
                    };
                    Ok(WeatherData {
                        location: clean_text(&row.get::<_, String>(0)?),
                        temperature: row.get(1)?,
                        condition: clean_column(row, 2)?,
                        humidity: row.get(3)?,
                        wind_speed: row.get(4)?,
                        alerts,
                        fetched_at: parse_datetime(row.get::<_, String>(9)?),
                    })
                },
            )
            .optional()?;
        Ok(weather)
    }

    // === Stock Operations ===

    /// Atomically insert or update stocks
    pub fn upsert_stocks(&self, stocks: &[StockData]) -> Result<()> {
        let tx = self.change()?;
        for stock in stocks {
            tx.execute("DELETE FROM stocks WHERE symbol = ?1", [&stock.symbol])?;
            tx.execute(
                "INSERT INTO stocks (symbol, name, price, change_percent, fetched_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    stock.symbol,
                    stock.name,
                    stock.price,
                    stock.change_percent,
                    stored_time(stock.fetched_at),
                ],
            )?;
        }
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
        self.conn.execute(
            "INSERT OR IGNORE INTO watchlist (symbol, display_order)
             SELECT ?1, COALESCE(MAX(display_order), -1) + 1 FROM watchlist",
            [symbol],
        )?;
        Ok(())
    }

    /// Get the watchlist with the symbols that the user removed
    pub fn get_watchlist_and_dismissed(&self) -> Result<Watchlist> {
        Ok(Watchlist {
            symbols: self.get_watchlist()?,
            dismissed: self.get_dismissed_symbols()?,
        })
    }

    /// Atomically make the changes that the user asked for, and return the result. Only the
    /// changes, because another process can have changed the rest.
    pub fn change_watchlist(&self, added: &[String], removed: &[String]) -> Result<Watchlist> {
        let tx = self.change()?;
        for symbol in removed {
            tx.execute("DELETE FROM watchlist WHERE symbol = ?1", [symbol])?;
            tx.execute(
                "INSERT OR IGNORE INTO dismissed_symbols (symbol) VALUES (?1)",
                [symbol],
            )?;
        }
        for symbol in added {
            tx.execute("DELETE FROM dismissed_symbols WHERE symbol = ?1", [symbol])?;
            self.add_to_watchlist(symbol)?;
        }
        let watchlist = self.get_watchlist_and_dismissed()?;
        tx.commit()?;
        Ok(watchlist)
    }

    /// Atomically add symbols that the news mentions, except those that the user removed, and
    /// return the result
    pub fn suggest_to_watchlist(&self, symbols: &[String]) -> Result<Watchlist> {
        let tx = self.change()?;
        let dismissed = self.get_dismissed_symbols()?;
        for symbol in symbols.iter().filter(|symbol| !dismissed.contains(symbol)) {
            self.add_to_watchlist(symbol)?;
        }
        let symbols = self.get_watchlist()?;
        tx.commit()?;
        Ok(Watchlist { symbols, dismissed })
    }

    /// Get symbols the user removed from the watchlist
    pub fn get_dismissed_symbols(&self) -> Result<Vec<String>> {
        self.query_symbols("SELECT symbol FROM dismissed_symbols ORDER BY symbol")
    }

    // === Project Operations ===

    /// Replace the stored projects with those of this GitHub user
    pub fn set_projects(&self, owner: &str, projects: &[Project]) -> Result<()> {
        let tx = self.change()?;
        tx.execute("DELETE FROM projects", [])?;
        for project in projects {
            tx.execute(
                "INSERT INTO projects (owner, name, words) VALUES (?1, ?2, ?3)",
                [owner, &project.name, &project.words.join(TAG_SEPARATOR)],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Get the stored projects of this GitHub user, in the order they were stored
    pub fn get_projects(&self, owner: &str) -> Result<Vec<Project>> {
        let mut statement = self
            .conn
            .prepare("SELECT name, words FROM projects WHERE owner = ?1 ORDER BY id")?;
        let projects = statement.query_map([owner], |row| {
            Ok(Project {
                name: row.get(0)?,
                words: row
                    .get::<_, String>(1)?
                    .split(TAG_SEPARATOR)
                    .filter(|word| !word.is_empty())
                    .map(String::from)
                    .collect(),
            })
        })?;
        Ok(projects.collect::<rusqlite::Result<_>>()?)
    }
}

/// Read a nullable text column that came from a remote API
fn clean_column(row: &rusqlite::Row, index: usize) -> rusqlite::Result<Option<String>> {
    Ok(row
        .get::<_, Option<String>>(index)?
        .map(|text| clean_text(&text)))
}

/// A time as text. They are compared as text, so all must be written alike, also by the SQL
/// in `prune_news_older_than_days`.
fn stored_time(time: Timestamp) -> String {
    time.display_with_offset(Offset::UTC).to_string()
}

/// Parse RFC3339 datetime string
///
/// Falls back to the UNIX epoch, so a corrupted record is shown as very old.
fn parse_datetime(s: String) -> Timestamp {
    s.parse().unwrap_or(Timestamp::UNIX_EPOCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hours(hours: i64) -> SignedDuration {
        SignedDuration::from_hours(hours)
    }
    use crate::test_helpers::{
        create_test_news_item, create_test_stock_data, create_test_weather_data,
    };

    fn headlines(db: &Database) -> Vec<String> {
        let news = db.get_latest_news().unwrap();
        news.into_iter().map(|n| n.headline).collect()
    }

    fn news_aged(headline: &str, age: SignedDuration) -> NewsItem {
        NewsItem {
            published_at: Timestamp::now() - age,
            ..create_test_news_item(headline)
        }
    }

    #[test]
    fn new_database_is_empty() {
        let db = Database::in_memory().unwrap();
        assert!(db.get_latest_news().unwrap().is_empty());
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
            ..news_aged("Breaking News", hours(3))
        };
        db.store_news(std::slice::from_ref(&item)).unwrap();

        assert_eq!(db.get_latest_news().unwrap(), [item]);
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

        let stored = &db.get_latest_news().unwrap()[0];
        assert!(stored.source.is_none());
        assert!(stored.url.is_none());
        assert!(stored.location.is_none());
    }

    fn batch(items: &[(&str, SignedDuration)]) -> Vec<NewsItem> {
        items
            .iter()
            .map(|(headline, age)| NewsItem {
                id: headline.to_string(),
                url: Some(format!("https://example.com/{headline}")),
                ..news_aged(headline, *age)
            })
            .collect()
    }

    #[test]
    fn latest_news_is_the_last_batch_in_api_order() {
        let db = Database::in_memory().unwrap();
        db.store_news(&batch(&[("yesterday", hours(24))])).unwrap();
        db.store_news(&batch(&[
            ("lead", hours(5)),
            ("second", hours(1)),
            ("third", hours(3)),
        ]))
        .unwrap();

        assert_eq!(headlines(&db), ["lead", "second", "third"]);
    }

    #[test]
    fn earlier_stories_stay_available_by_publication_time() {
        let db = Database::in_memory().unwrap();
        db.store_news(&batch(&[("old", hours(30)), ("older", hours(40))]))
            .unwrap();
        db.store_news(&batch(&[("new", hours(1)), ("old", hours(30))]))
            .unwrap();

        let now = Timestamp::now();
        let day: Vec<_> = db
            .get_news_between(now - hours(48), now - hours(24), 10)
            .unwrap()
            .into_iter()
            .map(|n| n.headline)
            .collect();
        // "old" was fetched twice but is stored once
        assert_eq!(day, ["old", "older"]);
    }

    #[test]
    fn an_empty_batch_is_the_latest_one() {
        let db = Database::in_memory().unwrap();
        db.store_news(&batch(&[("read", hours(1))])).unwrap();
        db.set_batch_time("newsapi", Timestamp::now()).unwrap();
        assert!(db.get_latest_news().unwrap().is_empty());
        // It can still be browsed
        let now = Timestamp::now();
        let kept = db.get_news_between(now - hours(24), now, 10);
        assert_eq!(kept.unwrap().len(), 1);
    }

    #[test]
    fn the_latest_news_of_an_older_database_is_found() {
        let db = Database::in_memory().unwrap();
        for (headline, age) in [("earlier", 2), ("latest", 1)] {
            let mut item = news_aged(headline, hours(age));
            item.id = headline.to_string();
            item.fetched_at = Timestamp::now() - hours(age);
            db.store_news(&[item]).unwrap();
        }
        db.execute_batch("DROP TABLE batches").unwrap();
        db.initialize_schema().unwrap();
        assert_eq!(headlines(&db), ["latest"]);

        // An older version that was used in between stores news without a batch
        let mut item = news_aged("in between", SignedDuration::from_mins(5));
        item.id = "in between".to_string();
        db.insert_news(&item).unwrap();
        db.initialize_schema().unwrap();
        assert_eq!(headlines(&db), ["in between"]);

        // An empty answer is newer than the news from before it
        let later = item.fetched_at + SignedDuration::from_mins(1);
        db.set_batch_time("newsapi", later).unwrap();
        db.initialize_schema().unwrap();
        assert!(headlines(&db).is_empty());
    }

    #[test]
    fn the_version_of_the_tables_is_noted_but_never_lowered() {
        let db = Database::in_memory().unwrap();
        let version = |db: &Database| -> u32 {
            let version = db
                .conn
                .pragma_query_value(None, "user_version", |r| r.get(0));
            version.unwrap()
        };
        assert_eq!(version(&db), SCHEMA_VERSION);
        db.execute_batch("PRAGMA user_version = 99").unwrap();
        db.initialize_schema().unwrap();
        assert_eq!(version(&db), 99);
    }

    /// A query for each story made the start take seconds after a few weeks
    #[test]
    fn the_latest_news_is_found_without_a_query_for_each_story() {
        let db = Database::in_memory().unwrap();
        let mut plan = db
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN SELECT * FROM news {LATEST}"))
            .unwrap();
        let steps: Vec<String> = plan
            .query_map([], |row| row.get("detail"))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        let steps = steps.join("\n");
        assert!(!steps.contains("CORRELATED"), "{steps}");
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
        db.store_news(&[NewsItem {
            headline: "a\u{1b}[2Jb".to_string(),
            ..create_test_news_item("old")
        }])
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
        let cutoff = hours(24 * 7);
        for (headline, age) in [
            ("outside", cutoff + SignedDuration::from_mins(1)),
            ("inside", cutoff - SignedDuration::from_mins(1)),
            ("latest", SignedDuration::from_mins(1)),
        ] {
            db.store_news(&batch(&[(headline, age)])).unwrap();
        }

        db.prune_news_older_than_days(7).unwrap();

        let now = Timestamp::now();
        let kept = db.get_news_between(now - hours(24 * 30), now, 10);
        let kept: Vec<_> = kept.unwrap().into_iter().map(|n| n.headline).collect();
        assert_eq!(kept, ["latest", "inside"]);
    }

    #[test]
    fn the_latest_stories_of_a_slow_blog_are_kept_until_it_is_gone() {
        let db = Database::in_memory().unwrap();
        for (connector, fetched_days_ago) in [("slow", 1), ("gone", 8)] {
            db.store_news(&[NewsItem {
                connector: connector.to_string(),
                fetched_at: Timestamp::now() - hours(24 * fetched_days_ago),
                ..news_aged(connector, hours(24 * 20))
            }])
            .unwrap();
        }
        db.prune_news_older_than_days(7).unwrap();
        assert_eq!(headlines(&db), ["slow"]);
    }

    #[test]
    fn undated_stories_that_are_no_longer_sent_are_deleted() {
        let db = Database::in_memory().unwrap();
        let story = crate::test_helpers::create_test_story("undated");
        let item = NewsItem::new(story, "feed", Timestamp::now() - hours(24 * 8));
        db.store_news(&[item]).unwrap();
        db.prune_news_older_than_days(7).unwrap();
        let count = "SELECT COUNT(*) FROM news";
        let left: i64 = db.conn.query_row(count, [], |row| row.get(0)).unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn stories_that_share_a_link_are_all_stored() {
        let db = Database::in_memory().unwrap();
        let story = |headline: &str| crate::models::Story {
            url: Some("https://a.example/releases".to_string()),
            ..crate::test_helpers::create_test_story(headline)
        };
        let stories = vec![story("Release 1.1"), story("Release 1.0")];
        let items = NewsItem::batch(stories, "feed", Timestamp::now());
        assert_eq!(db.store_news(&items).unwrap().len(), 2);
        assert_eq!(headlines(&db), ["Release 1.1", "Release 1.0"]);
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
             INSERT INTO news (headline, url, published_at, fetched_at)
                 VALUES ('old', 'https://example.com', '2025-12-01T00:00:00+00:00',
                         '2025-12-01T00:00:00+00:00');
             INSERT INTO weather (location, fetched_at)
                 VALUES ('Miami, FL', '2025-12-01T00:00:00+00:00');",
        )
        .unwrap();
        let db = Database::from_connection(conn).unwrap();
        let old = &db.get_latest_news().unwrap()[0];
        assert_eq!(
            (&*old.connector, &*old.id),
            ("newsapi", "https://example.com")
        );
        assert!(old.dated && old.tags.is_empty() && old.score.is_none());
        // The same story replaces the old row
        db.store_news(&[NewsItem {
            location: Some("Miami, FL".to_string()),
            ..create_test_news_item("story")
        }])
        .unwrap();
        assert_eq!(
            db.get_latest_news().unwrap()[0].location.as_deref(),
            Some("Miami, FL")
        );
        let weather = db.get_weather("Miami, FL").unwrap().unwrap();
        assert_eq!(weather.alerts, Alerts::None);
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
    fn a_story_is_recognised_by_its_connector_and_id() {
        for (first, second, stored) in [
            (("hn", "1"), ("hn", "1"), 1),
            (("hn", "1"), ("hn", "2"), 2),
            // The same link on two sites keeps both, with their own points
            (("hn", "1"), ("lobsters", "1"), 2),
        ] {
            let db = Database::in_memory().unwrap();
            for (connector, id) in [first, second] {
                db.store_news(&[NewsItem {
                    connector: connector.to_string(),
                    id: id.to_string(),
                    ..create_test_news_item("same")
                }])
                .unwrap();
            }
            let now = Timestamp::now();
            let news = db
                .get_news_between(now - hours(24), now + hours(24), 10)
                .unwrap();
            assert_eq!(news.len(), stored, "{first:?} then {second:?}");
        }
    }

    #[test]
    fn each_connector_keeps_its_own_latest_batch() {
        let db = Database::in_memory().unwrap();
        let store = |connector: &str, ids: &[&str]| {
            let items: Vec<_> = ids
                .iter()
                .map(|id| NewsItem {
                    connector: connector.to_string(),
                    id: id.to_string(),
                    ..create_test_news_item(id)
                })
                .collect();
            db.store_news(&items).unwrap();
        };
        store("hn", &["h1", "h2"]);
        store("lobsters", &["l1"]);
        store("hn", &["h3", "h2"]);
        assert_eq!(headlines(&db), ["l1", "h3", "h2"]);
    }

    #[test]
    fn popularity_is_compared_with_an_earlier_fetch() {
        let db = Database::in_memory().unwrap();
        let now = Timestamp::now();
        let fetch = |minutes_ago: i64, score: u32| {
            let item = NewsItem {
                score: Some(score),
                comments: Some(10),
                tags: vec!["rust".to_string(), "async io".to_string()],
                fetched_at: now - SignedDuration::from_mins(minutes_ago),
                ..create_test_news_item("rising")
            };
            db.store_news(&[item]).unwrap().remove(0)
        };
        assert_eq!(fetch(100, 20).earlier, None);
        fetch(40, 50);
        // Ten minutes are too short to compare
        fetch(10, 90);
        let latest = fetch(0, 100);

        let snapshot = Snapshot {
            at: now - SignedDuration::from_mins(40),
            score: Some(50),
            comments: Some(10),
        };
        assert_eq!(latest.earlier, Some(snapshot));
        assert_eq!(db.get_latest_news().unwrap(), [latest]);

        db.execute_batch(
            "UPDATE observations SET observed_at = '2020-01-01T00:00:00+00:00'
                          WHERE score = 50",
        )
        .unwrap();
        db.prune_news_older_than_days(7).unwrap();
        let left: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM observations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 3);
    }

    #[test]
    fn a_story_without_a_date_keeps_the_time_it_was_first_seen() {
        let db = Database::in_memory().unwrap();
        let first = Timestamp::now() - hours(24 * 8);
        for fetched_at in [first, Timestamp::now()] {
            let story = crate::test_helpers::create_test_story("undated");
            let item = NewsItem::new(story, "feed", fetched_at);
            assert_eq!(db.store_news(&[item]).unwrap()[0].published_at, first);
        }
        // Or it would be new again when it is next sent
        db.prune_news_older_than_days(7).unwrap();
        assert!(db.get_latest_news().unwrap().iter().any(|n| !n.dated));
    }

    #[test]
    fn a_day_includes_its_start_but_not_its_end() {
        let db = Database::in_memory().unwrap();
        let start = Timestamp::now() - hours(24 * 2);
        let end = start + hours(24);
        for (headline, published_at) in [
            ("before", start - SignedDuration::from_secs(1)),
            ("start", start),
            ("end", end),
        ] {
            db.store_news(&[NewsItem {
                published_at,
                id: headline.to_string(),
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
        let alert = Alert {
            title: "Wind Advisory".to_string(),
            description: "High winds expected".to_string(),
            severity: "Moderate".to_string(),
        };
        for alerts in [Alerts::None, Alerts::Unknown, Alerts::Active(alert)] {
            let data = WeatherData {
                alerts,
                ..create_test_weather_data("San Francisco")
            };
            db.upsert_weather(&data).unwrap();
            assert_eq!(db.get_weather("San Francisco").unwrap(), Some(data));
        }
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
            fetched_at: Timestamp::now() - hours(1),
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
        db.upsert_stocks(std::slice::from_ref(&data)).unwrap();

        assert_eq!(db.get_watchlist_stocks().unwrap(), [data]);
    }

    #[test]
    fn upsert_stock_replaces_existing_row() {
        let db = Database::in_memory().unwrap();
        db.add_to_watchlist("MSFT").unwrap();
        db.upsert_stocks(&[create_test_stock_data("MSFT")]).unwrap();
        db.upsert_stocks(&[StockData {
            price: Some(405.0),
            ..create_test_stock_data("MSFT")
        }])
        .unwrap();

        let stocks = db.get_watchlist_stocks().unwrap();
        assert_eq!(stocks.len(), 1);
        assert_eq!(stocks[0].price, Some(405.0));
    }

    #[test]
    fn watchlist_stocks_are_filtered_and_in_watchlist_order() {
        let db = Database::in_memory().unwrap();
        db.upsert_stocks(&["SPY", "QQQ", "DIA", "GOOGL"].map(create_test_stock_data))
            .unwrap();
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

    fn symbols(symbols: &[&str]) -> Vec<String> {
        symbols.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn watchlist_changes_are_remembered() {
        let db = Database::in_memory().unwrap();
        let change = |added: &[&str], removed: &[&str]| {
            let changed = db.change_watchlist(&symbols(added), &symbols(removed));
            let Watchlist { symbols, dismissed } = changed.unwrap();
            assert_eq!(db.get_watchlist().unwrap(), symbols);
            assert_eq!(db.get_dismissed_symbols().unwrap(), dismissed);
            (symbols, dismissed)
        };
        let both = |list: &[&str], dismissed: &[&str]| (symbols(list), symbols(dismissed));
        assert_eq!(change(&["AAPL", "MSFT"], &[]), both(&["AAPL", "MSFT"], &[]));
        assert_eq!(
            change(&["TSLA"], &["AAPL"]),
            both(&["MSFT", "TSLA"], &["AAPL"])
        );
        assert_eq!(
            change(&["AAPL"], &["TSLA"]),
            both(&["MSFT", "AAPL"], &["TSLA"])
        );

        let suggested = db.suggest_to_watchlist(&symbols(&["TSLA", "NVDA", "MSFT"]));
        assert_eq!(suggested.unwrap().symbols, ["MSFT", "AAPL", "NVDA"]);
        assert_eq!(db.get_dismissed_symbols().unwrap(), ["TSLA"]);
    }

    /// The terminal and the timer behind the phone page can write at the same time
    #[test]
    fn a_write_waits_for_another_process() {
        let path = std::env::temp_dir().join(format!("shared-{}.db", std::process::id()));
        let db = Database::open(&path).unwrap();
        let undated = [NewsItem {
            dated: false,
            ..create_test_news_item("Undated")
        }];
        let writes: [&dyn Fn() -> Result<()>; 3] = [
            &|| db.store_news(&undated).map(|_| ()),
            &|| db.suggest_to_watchlist(&symbols(&["SPY"])).map(|_| ()),
            &|| db.change_watchlist(&symbols(&["QQQ"]), &[]).map(|_| ()),
        ];
        for write in writes {
            let other = Database::open(&path).unwrap();
            other.conn.execute_batch("BEGIN IMMEDIATE").unwrap();
            let other = std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(100));
                other.conn.execute_batch("COMMIT").unwrap();
            });
            write().unwrap();
            other.join().unwrap();
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn projects_are_replaced_and_belong_to_one_user() {
        let db = Database::in_memory().unwrap();
        let project = |name: &str, words: &[&str]| Project {
            name: name.to_string(),
            words: words.iter().map(|w| w.to_string()).collect(),
        };
        db.set_projects("ana", &[project("old", &["perl"])])
            .unwrap();
        let projects = [
            project("z", &["rust", "machine-learning"]),
            project("a", &[]),
        ];
        db.set_projects("ana", &projects).unwrap();
        assert_eq!(db.get_projects("ana").unwrap(), projects);
        assert!(db.get_projects("ben").unwrap().is_empty());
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

        let result = db.change_watchlist(&symbols(&["MSFT", "BAD"]), &symbols(&["AAPL"]));

        assert!(result.is_err());
        assert_eq!(db.get_watchlist().unwrap(), ["AAPL"]);
        assert!(db.get_dismissed_symbols().unwrap().is_empty());
    }

    #[test]
    fn corrupted_timestamp_falls_back_to_epoch() {
        assert_eq!(
            parse_datetime("not a date".to_string()),
            Timestamp::UNIX_EPOCH
        );
    }

    #[test]
    fn tags_stored_before_there_was_a_limit_are_cut_off() {
        let db = Database::in_memory().unwrap();
        let mut item = create_test_news_item("Tagged");
        item.tags = (0..1000).map(|n| n.to_string()).collect();
        db.insert_news(&item).unwrap();
        db.set_batch_time(&item.connector, item.fetched_at).unwrap();
        assert_eq!(db.get_latest_news().unwrap()[0].tags.len(), MAX_TAGS);
    }

    #[test]
    fn a_story_with_a_date_in_the_future_is_deleted_too() {
        let db = Database::in_memory().unwrap();
        for (headline, fetched) in [("Gone", 8), ("Still sent", 0)] {
            let mut item = news_aged(headline, -hours(24 * 400));
            item.fetched_at = Timestamp::now() - hours(24 * fetched);
            item.connector = headline.to_string();
            item.id = headline.to_string();
            db.store_news(&[item]).unwrap();
        }
        db.prune_news_older_than_days(7).unwrap();
        assert_eq!(headlines(&db), ["Still sent"]);
    }

    /// Databases hold times in this form, and SQLite compares them as text
    #[test]
    fn times_are_stored_alike() {
        for text in [
            "2026-12-28T15:00:00+00:00",
            "2026-12-28T15:00:00.123456789+00:00",
        ] {
            assert_eq!(stored_time(text.parse().unwrap()), text);
        }
        let earlier_and_later = [0, 100_000_000, 120_000_000, 123_456_789]
            .map(|nanosecond| stored_time(Timestamp::constant(1_798_470_000, nanosecond)));
        assert!(earlier_and_later.is_sorted(), "{earlier_and_later:?}");
    }
}
