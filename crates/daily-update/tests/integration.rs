//! Integration tests for The Daily Update
//!
//! Exercises config, on-disk database, app state, and UI together.

use std::path::Path;

use app::App;
use config::feed::ConnectorConfig;
use config::settings::Config;
use data::db::Database;
use data::test_helpers::{create_test_news_item, create_test_stock_data, create_test_weather_data};
use jiff::tz::TimeZone;
use ratatui::{backend::TestBackend, Terminal};

#[test]
fn cached_data_survives_restart_and_is_displayed() {
    let path =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("restart-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let config = Config {
        connectors: ConnectorConfig::starter_set(),
        ..Config::default()
    };

    // First session populates the cache
    {
        let db = Database::open(&path).unwrap();
        db.store_news(&[create_test_news_item("Cached headline")])
            .unwrap();
        db.upsert_weather(&create_test_weather_data(&config.general.default_location))
            .unwrap();
        db.add_to_watchlist("MSFT").unwrap();
        db.upsert_stocks(&[create_test_stock_data("MSFT")]).unwrap();
    }

    // Second session shows it before any fetch
    let app = App::new(config, Database::open(&path).unwrap(), TimeZone::UTC);
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal
        .draw(|frame| ui::layout::render(frame, &app))
        .unwrap();
    let screen = terminal.backend().to_string();

    for expected in ["Cached headline", "New York,US", "MSFT", "150.00"] {
        assert!(screen.contains(expected), "missing {expected:?}:\n{screen}");
    }
    std::fs::remove_file(&path).unwrap();
}
