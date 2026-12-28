//! UI rendering tests for The Daily Update TUI.
//!
//! Uses Ratatui's TestBackend to verify that all panels render correctly
//! without needing a real terminal.

use ratatui::{backend::TestBackend, buffer::Buffer, style::Color, Terminal};

use app::{App, Panel};
use config::settings::Config;
use data::db::Database;
use data::models::{NewsItem, StockData, WeatherData, WeatherSource};
use data::test_helpers::{create_test_news_item, create_test_stock_data, create_test_weather_data};

// ── Test Helpers ──

fn draw(app: &App, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|f| ui::layout::render(f, app)).unwrap();
    terminal.backend().buffer().clone()
}

fn render_sized(app: &App, width: u16, height: u16) -> String {
    draw(app, width, height)
        .content()
        .chunks(width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect::<String>() + "\n")
        .collect()
}

fn render(app: &App) -> String {
    render_sized(app, 120, 40)
}

#[track_caller]
fn assert_shows(output: &str, expected: &[&str]) {
    for text in expected {
        assert!(output.contains(text), "missing {text:?} in:\n{output}");
    }
}

fn empty_app() -> App {
    App::new(Config::default(), Database::in_memory().unwrap())
}

fn news(headline: &str, source: &str) -> NewsItem {
    NewsItem {
        source: Some(source.to_string()),
        ..create_test_news_item(headline)
    }
}

fn stock(symbol: &str, price: f64, change: f64) -> StockData {
    StockData {
        price: Some(price),
        change_percent: Some(change),
        ..create_test_stock_data(symbol)
    }
}

fn weather(location: &str, condition: &str) -> WeatherData {
    WeatherData {
        condition: Some(condition.to_string()),
        ..create_test_weather_data(location)
    }
}

fn app_with_data() -> App {
    let mut app = empty_app();
    app.news = vec![
        news("Tech stocks rally on earnings", "Reuters"),
        news("Fed holds rates steady", "AP"),
    ];
    app.stocks = vec![stock("SPY", 450.25, 1.5), stock("AAPL", 175.50, -0.75)];
    app.weather = Some(weather("New York", "Clear"));
    app
}

// ── Dashboard ──

#[test]
fn dashboard_shows_all_panels() {
    let output = render(&app_with_data());
    assert_shows(
        &output,
        &[
            "NEWS",
            "Tech stocks rally on earnings",
            "(Reuters, just now)",
            "Fed holds rates steady",
            "STOCKS",
            "SPY",
            "450.25",
            "+1.50% ▲",
            "AAPL",
            "175.50",
            "-0.75% ▼",
            "New York",
            "Today",
        ],
    );
    for hidden in ["Help - The Daily Update", "Add to Watchlist", "Refreshing"] {
        assert!(!output.contains(hidden), "{hidden:?} should be hidden");
    }
}

#[test]
fn empty_dashboard_shows_placeholders() {
    assert_shows(
        &render(&empty_app()),
        &[
            "No news available",
            "┌ STOCKS ",
            "No stock prices yet",
            "Weather unavailable",
        ],
    );
}

#[test]
fn renders_at_small_and_large_sizes() {
    let mut app = app_with_data();
    assert_shows(&render_sized(&app, 40, 15), &["NEWS"]);
    assert_shows(&render_sized(&app, 200, 60), &["NEWS", "STOCKS"]);

    app.weather_expanded = true;
    app.help_open = true;
    assert_shows(&render_sized(&app, 200, 60), &["Help - The Daily Update"]);
}

#[test]
fn fetch_state_and_errors_are_shown() {
    let mut app = app_with_data();
    app.fetching = true;
    app.errors.news = Some("API rate limit exceeded".to_string());
    app.errors.stocks = Some("Tiingo API error".to_string());
    assert_shows(
        &render(&app),
        &[
            "Refreshing...",
            "⚠ API rate limit exceeded",
            "⚠ Tiingo API error",
        ],
    );
}

#[test]
fn active_panel_has_highlighted_border() {
    let mut app = app_with_data();
    let border_colors = |app: &App| {
        let buffer = draw(app, 120, 40);
        let stocks_top = (1..40).find(|&y| buffer[(0, y)].symbol() == "┌").unwrap();
        (buffer[(0, 0)].fg, buffer[(0, stocks_top)].fg)
    };

    assert_eq!(app.active_panel, Panel::News);
    assert_eq!(border_colors(&app), (Color::Cyan, Color::DarkGray));
    app.next_panel();
    assert_eq!(border_colors(&app), (Color::DarkGray, Color::Cyan));
}

// ── Status Bar ──

#[test]
fn status_bar_shows_selected_date() {
    let mut app = empty_app();
    let date = app.effective_date() - chrono::Duration::days(2);
    app.selected_date = Some(date);
    let output = render(&app);
    assert_shows(&output, &[&date.format("%a %b %d").to_string()]);
    assert!(!output.contains("Today"));
}

#[test]
fn status_bar_and_help_follow_vim_mode() {
    let mut app = empty_app();
    assert_shows(&render(&app), &["[←/→] Date  [↑/↓] Nav"]);
    app.help_open = true;
    assert_shows(&render(&app), &["↑ / ↓", "← / →"]);

    app.config.general.vim_mode = true;
    assert_shows(&render(&app), &["j / k", "h / l"]);
    app.help_open = false;
    assert_shows(&render(&app), &["[h/l] Date  [j/k] Nav"]);
}

// ── Weather Widget ──

#[test]
fn collapsed_weather_shows_summary_and_alert_marker() {
    let mut app = empty_app();
    app.weather = Some(weather("Miami", "Clear sky"));
    let output = render(&app);
    assert_shows(&output, &["☀", "Miami", "72°F"]);
    assert!(!output.contains("⚠"));

    app.weather.as_mut().unwrap().alert_title = Some("Tornado Warning".to_string());
    assert_shows(&render(&app), &["⚠"]);
}

#[test]
fn expanded_weather_shows_details_and_alert() {
    let mut app = empty_app();
    app.weather = Some(WeatherData {
        humidity: None,
        alert_title: Some("Hurricane Warning".to_string()),
        alert_description: Some("Major hurricane approaching".to_string()),
        ..weather("Miami", "Stormy")
    });
    app.weather_source = WeatherSource::NewsContext;
    app.weather_expanded = true;
    assert_shows(
        &render(&app),
        &[
            "WEATHER",
            "Miami (from news context) - Stormy",
            "Temperature: 72°F",
            "Humidity: N/A",
            "Wind: 10.0 mph",
            "⚠ ALERT: Hurricane Warning",
            "Major hurricane approaching",
        ],
    );
}

// ── Modals ──

#[test]
fn help_overlay_lists_every_section() {
    let mut app = empty_app();
    app.help_open = true;
    assert_shows(
        &render(&app),
        &[
            "Help - The Daily Update",
            "Navigation",
            "Switch panels",
            "Date Navigation",
            "Jump to today",
            "Actions",
            "Refresh all data",
            "Toggle weather panel",
            "Open stock browser",
            "Quit application",
            "Press any key to close",
        ],
    );
}

#[test]
fn stock_browser_shows_list_filter_and_help() {
    let mut app = empty_app();
    app.open_stock_browser();
    // Wide enough that the help text isn't truncated by the 50%-width modal
    assert_shows(
        &render_sized(&app, 160, 40),
        &[
            "Add to Watchlist",
            "Type to filter...",
            "[x] SPY",
            "[ ] AAPL",
            "Navigate",
            "Toggle",
            "Save",
            "Cancel",
        ],
    );

    app.stock_browser.filter = "zzz".to_string();
    assert_shows(&render(&app), &["zzz", "No stocks match your filter"]);
}

// ── Regressions ──

#[test]
fn every_state_renders_at_every_small_size() {
    let mut app = app_with_data();
    app.open_stock_browser();
    app.stock_browser_open = false;
    for (expanded, browser, help) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ] {
        app.weather_expanded = expanded;
        app.stock_browser_open = browser;
        app.help_open = help;
        for width in 1..=30 {
            for height in 1..=20 {
                draw(&app, width, height);
            }
        }
    }
}

#[test]
fn stock_browser_scrolls_to_the_selection() {
    let mut app = empty_app();
    app.open_stock_browser();
    app.stock_browser_prev();
    assert_shows(
        &render_sized(&app, 80, 24),
        &["NVDA", "Toggle", "Save", "Cancel"],
    );
}

#[test]
fn help_fits_a_standard_terminal() {
    let mut app = empty_app();
    app.help_open = true;
    assert_shows(
        &render_sized(&app, 80, 24),
        &[
            "Quit application",
            "Show this help",
            "Press any key to close",
        ],
    );
}

#[test]
fn weather_errors_are_shown() {
    let mut app = empty_app();
    app.errors.weather = Some("HTTP 401".to_string());
    assert_shows(&render(&app), &["update failed"]);
    app.weather_expanded = true;
    assert_shows(&render(&app), &["⚠ HTTP 401"]);
}

#[test]
fn collapsed_weather_fits_long_city_names() {
    let mut app = empty_app();
    app.weather = Some(WeatherData {
        alert_title: Some("Flood Warning".to_string()),
        ..weather("San Francisco", "Clear")
    });
    app.weather_source = WeatherSource::NewsContext;
    assert_shows(&render(&app), &["San Francisco 72°F", "⚠", "[news]"]);
}

#[test]
fn stocks_beyond_the_visible_cards_are_counted() {
    let mut app = empty_app();
    app.stocks = (0..8).map(|i| stock(&format!("S{i}"), 1.0, 0.0)).collect();
    assert_shows(&render(&app), &["+2 more"]);
}

#[test]
fn stock_cards_show_the_company_name() {
    let mut app = empty_app();
    app.stocks = vec![stock("SPY", 1.0, 0.0)];
    assert_shows(&render(&app), &["SPY Inc."]);
}

#[test]
fn a_failed_alert_check_is_visible() {
    let mut app = empty_app();
    app.weather = Some(WeatherData {
        alerts_unavailable: true,
        ..weather("Miami", "Clear")
    });
    assert_shows(&render(&app), &["alerts?"]);
    app.weather_expanded = true;
    assert_shows(&render(&app), &["Alerts unavailable"]);
}

#[test]
fn empty_states_explain_themselves() {
    let mut app = empty_app();
    app.watchlist.clear();
    app.date_prev();
    assert_shows(
        &render(&app),
        &[
            "No headlines were saved for this day",
            "No stocks in watchlist",
        ],
    );
}

#[test]
fn failed_watchlist_save_is_shown_in_the_browser() {
    let mut app = empty_app();
    app.open_stock_browser();
    app.stock_browser.error = Some("Not saved: disk full".to_string());
    assert_shows(&render(&app), &["⚠ Not saved: disk full"]);
}
