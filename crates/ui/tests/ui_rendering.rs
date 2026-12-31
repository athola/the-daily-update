//! UI rendering tests for The Daily Update TUI.
//!
//! Uses Ratatui's TestBackend to verify that all panels render correctly
//! without needing a real terminal.

use ratatui::{backend::TestBackend, buffer::Buffer, style::Color, Terminal};

use app::{App, Panel};
use config::feed::ConnectorConfig;
use config::settings::Config;
use data::db::Database;
use data::models::{Alert, Alerts, NewsItem, StockData, WeatherData};
use data::test_helpers::{create_test_news_item, create_test_stock_data, create_test_weather_data};
use jiff::{tz::TimeZone, SignedDuration, Timestamp};
use ranking::{Ranked, View};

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
    let config = Config {
        connectors: ConnectorConfig::starter_set(),
        ..Config::default()
    };
    App::new(config, Database::in_memory().unwrap(), TimeZone::UTC)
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

fn alert(title: &str) -> Alerts {
    Alerts::Active(Alert {
        title: title.to_string(),
        ..Alert::default()
    })
}

fn app_with_data() -> App {
    let mut app = empty_app();
    app.news = vec![
        news("Tech stocks rally on earnings", "Reuters").into(),
        news("Fed holds rates steady", "AP").into(),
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
            "Reuters",
            "Fed holds rates steady",
            "STOCKS",
            "SPY",
            "450.25",
            "+1.50% ▲",
            "SPY Inc.",
            "AAPL",
            "175.50",
            "-0.75% ▼",
            "New York",
            "Today",
        ],
    );
    for hidden in ["Help - The Daily Update", "Edit Watchlist", "Refreshing"] {
        assert!(!output.contains(hidden), "{hidden:?} should be hidden");
    }
}

#[test]
fn empty_dashboard_shows_placeholders() {
    assert_shows(
        &render(&empty_app()),
        &[
            "No news. Press 'r' to refresh.",
            "┌ STOCKS ",
            "No stock prices yet. Press 'r' to",
            "refresh.",
            "Weather unavailable",
        ],
    );
}

#[test]
fn renders_at_small_and_large_sizes() {
    let mut app = app_with_data();
    assert_shows(&render_sized(&app, 40, 15), &["NEWS"]);
    assert_shows(&render_sized(&app, 200, 60), &["NEWS", "STOCKS"]);

    // Help and quitting stay in sight on a standard terminal, even at the busiest
    app.fetching = true;
    app.date_prev();
    assert_shows(
        &render_sized(&app, 80, 24),
        &["Refreshing... |", "[?] Help", "[q] Quit"],
    );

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
        let output = render(app);
        let title = |row: &str| Some(row[..row.find("┌ STOCKS")?].chars().count() as u16);
        let (stocks_top, stocks_left) = (0..)
            .zip(output.lines())
            .find_map(|(y, row)| Some((y, title(row)?)))
            .unwrap();
        (buffer[(0, 0)].fg, buffer[(stocks_left, stocks_top)].fg)
    };

    assert_eq!(app.active_panel, Panel::News);
    assert_eq!(border_colors(&app), (Color::Cyan, Color::DarkGray));
    app.next_panel();
    assert_eq!(border_colors(&app), (Color::DarkGray, Color::Cyan));
}

// ── News ──

#[test]
fn stories_show_their_numbers_and_why_they_are_there() {
    let mut app = empty_app();
    let post = |headline: &str, score, comments| Ranked {
        pace: Some(4.2),
        ..Ranked::from(NewsItem {
            connector: "lobsters".to_string(),
            source: None,
            score,
            comments,
            ..create_test_news_item(headline)
        })
    };
    app.news = vec![
        Ranked {
            rising: true,
            topics: vec!["rust".to_string()],
            also_on: vec!["hackernews".to_string()],
            ..post("A faster parser", Some(312), Some(1))
        },
        Ranked {
            discovery: true,
            ..post("Something else", Some(1), None)
        },
    ];
    let output = render(&app);
    assert_shows(
        &output,
        &[
            "NEWS For you, 50% popularity",
            "↑ A faster parser",
            "lobsters · 312 points · 1 comment · just now",
            "◇ Something else",
            "matches rust · 4.2x the usual pace · also on",
        ],
    );
    assert!(!output.contains("outside your interests"), "not selected");
    assert_shows(
        &render_sized(&app, 80, 24),
        &["matches rust · 4.2x the usual pace · also on hackernews · lobsters"],
    );

    app.news_next();
    assert_shows(&render(&app), &["popular, outside your interests"]);
}

#[test]
fn a_story_without_a_date_says_when_it_was_first_seen() {
    let mut app = empty_app();
    let mut item = news("Undated", "Blog");
    item.dated = false;
    app.news = vec![item.into()];
    assert_shows(&render(&app), &["Undated", "Blog · first seen just now"]);
}

#[test]
fn the_title_names_the_view_and_the_filter() {
    let mut app = empty_app();
    app.next_view();
    app.next_connector();
    app.next_connector();
    assert_shows(&render(&app), &["NEWS Rising, only hackernews"]);
    assert_shows(&render(&app), &["No news from hackernews."]);
    app.next_view();
    assert_shows(&render(&app), &["NEWS Latest, only hackernews"]);
}

#[test]
fn the_projects_view_says_which_project_a_story_fits() {
    let mut config = Config {
        connectors: ConnectorConfig::starter_set(),
        ..Config::default()
    };
    let words = vec!["ratatui".to_string()];
    config.github.projects.insert("my-app".to_string(), words);
    let mut app = App::new(
        config.clone(),
        Database::in_memory().unwrap(),
        TimeZone::UTC,
    );
    app.view = View::Latest;
    app.next_view();
    assert_shows(
        &render(&app),
        &[
            "NEWS Your projects, 50% popularity",
            "No news. Press 'r' to refresh.",
        ],
    );

    let db = Database::in_memory().unwrap();
    db.store_news(&[news("Ratatui 1.0", "example.com")])
        .unwrap();
    let mut app = App::new(config, db, TimeZone::UTC);
    app.view = View::Latest;
    app.next_view();
    assert_shows(&render(&app), &["Ratatui 1.0", "fits my-app (ratatui)"]);
}

// ── Status Bar ──

#[test]
fn status_bar_shows_selected_date() {
    let mut app = empty_app();
    app.selected_date = Some(jiff::civil::date(2026, 1, 5));
    let output = render(&app);
    assert_shows(&output, &["Mon Jan 05"]);
    assert!(!output.contains("Today"));
}

#[test]
fn status_bar_and_help_follow_vim_mode() {
    let mut app = empty_app();
    assert_shows(&render(&app), &["[↑/↓] Nav  [←/→] Date"]);
    app.help_open = true;
    assert_shows(&render(&app), &["↑ / ↓", "← / →"]);

    app.config.general.vim_mode = true;
    assert_shows(&render(&app), &["j / k", "h / l"]);
    app.help_open = false;
    assert_shows(&render(&app), &["[j/k] Nav  [h/l] Date"]);
}

// ── Weather Widget ──

#[test]
fn collapsed_weather_shows_summary_and_alert_marker() {
    let mut app = empty_app();
    app.weather = Some(weather("Miami", "Clear sky"));
    let output = render(&app);
    assert_shows(&output, &["☀", "Miami", "72°F"]);
    assert!(!output.contains("⚠"));

    app.weather.as_mut().unwrap().alerts = alert("Tornado Warning");
    assert_shows(&render(&app), &["⚠"]);
}

#[test]
fn expanded_weather_shows_details_and_alert() {
    let mut app = empty_app();
    app.weather = Some(WeatherData {
        humidity: None,
        alerts: Alerts::Active(Alert {
            title: "Hurricane Warning".to_string(),
            description: "Major hurricane approaching".to_string(),
            severity: "Extreme".to_string(),
        }),
        ..weather("Miami", "Stormy")
    });
    app.weather_expanded = true;
    assert_shows(
        &render(&app),
        &[
            "WEATHER",
            "Miami - Stormy",
            "Temperature: 72°F",
            "Humidity: N/A",
            "Wind: 10.0 mph",
            "⚠ ALERT (Extreme): Hurricane Warning",
            "Major hurricane approaching",
        ],
    );
}

// ── Use of the Space ──

/// Fifty stories, a usual watchlist and the weather
fn full_app() -> App {
    let mut app = empty_app();
    let story = |n: u32| NewsItem {
        score: Some(1000 + n),
        comments: Some(100 + n),
        url: Some(format!("https://example.com/{n}")),
        ..news(
            &format!("Story {n:02} with a headline of the usual length for a site"),
            "Hacker News",
        )
    };
    app.news = (0..50).map(|n| story(n).into()).collect();
    for ranked in &mut app.news {
        ranked.pace = Some(1.5);
    }
    app.stocks = vec![
        stock("SPY", 512.3, 0.4),
        stock("QQQ", 441.2, -0.8),
        stock("DIA", 389.9, 0.1),
    ];
    app.weather = Some(weather("New York", "Clear"));
    app
}

/// A closed and an open iPhone Duo, and common terminals
const SIZES: [(u16, u16); 7] = [
    (45, 31),
    (80, 24),
    (82, 50),
    (118, 31),
    (120, 40),
    (200, 50),
    (240, 60),
];

#[test]
fn most_of_the_height_goes_to_stories() {
    let app = full_app();
    for (width, height) in SIZES {
        let output = render_sized(&app, width, height);
        let rows: Vec<&str> = output.lines().collect();
        let stories = rows.iter().filter(|row| row.contains(" Story ")).count();
        let least = (height as usize * 11 / 20).min(50);
        assert!(stories >= least, "{width}x{height}: {stories}\n{output}");
        // What tells stories apart must not be cut off with the end of a headline
        for row in rows.iter().filter(|row| row.contains(" Story ")) {
            assert!(
                row.trim_end_matches('│').trim_end().ends_with("now"),
                "{row}"
            );
        }
        assert_shows(&output, &["SPY", "512.30", "+0.40%", "DIA", "72°F"]);
    }
}

#[test]
fn no_line_across_the_screen_is_empty() {
    for (width, height) in SIZES {
        let output = render_sized(&full_app(), width, height);
        let empty = |row: &&str| row.chars().all(|c| c == ' ' || c == '│');
        assert_eq!(output.lines().filter(empty).count(), 0, "{output}");
    }
}

#[test]
fn a_wide_screen_says_more_about_each_story() {
    let mut app = full_app();
    app.news[1].pace = Some(2.0);
    for (width, shown) in [
        (80, &["1000 pts"][..]),
        (100, &["Hacker News        1001 pts"]),
        (
            200,
            &["Hacker News", "1000 pts", "100 cmts", "2.0x the usual pace"],
        ),
    ] {
        assert_shows(&render_sized(&app, width, 40), shown);
    }
    assert!(
        !render_sized(&app, 100, 40).contains("2.0x"),
        "not selected"
    );
}

#[test]
fn details_stay_together_on_a_very_wide_screen() {
    let output = render_sized(&full_app(), 240, 60);
    let row = output.lines().find(|row| row.contains(" Story 01"));
    let inside = row.unwrap().trim_matches('│').trim();
    // Between any two parts of a row
    let widest = inside.split(|c| c != ' ').map(str::len).max();
    assert!(widest.unwrap() < 45, "{inside}");
}

#[test]
fn the_selected_story_is_shown_in_full() {
    let mut app = empty_app();
    let headline = "A headline that is much too long for one line of a phone, up to its end";
    app.news = vec![NewsItem {
        score: Some(312),
        url: Some("https://example.com/story".to_string()),
        ..news(headline, "Lobsters")
    }
    .into()];
    for (width, height) in [(45, 31), (82, 50), (120, 40)] {
        let output = render_sized(&app, width, height);
        assert_shows(&output, &["STORY", "its end", "Lobsters · 312 points"]);
    }
    assert_shows(&render(&app), &["https://example.com/story"]);

    // Without room for the panel, one line goes on where the row stops
    let output = render_sized(&app, 80, 24);
    assert!(!output.contains("STORY"));
    let mut rows = output.lines().filter(|row| row.contains('…'));
    let start = rows.next().unwrap().split_once('…').unwrap().0;
    let start = start.trim_start_matches(['│', '▶', '•', ' ']);
    let rest = rows.next().unwrap().split_once('…').unwrap().1;
    let (rest, details) = rest.split_once(" · ").unwrap();
    assert_eq!(format!("{start}{rest}"), headline);
    assert!(details.contains("Lobsters"), "{details}");
}

#[test]
fn dates_in_the_list_are_short_and_line_up() {
    let mut app = empty_app();
    let story = |days: i64, dated| NewsItem {
        dated,
        published_at: Timestamp::now() - SignedDuration::from_hours(24 * days + 1),
        ..news(&format!("Story of {days} days"), "Blog")
    };
    app.news = [story(3, true), story(364, false), story(800, true)]
        .map(Ranked::from)
        .to_vec();
    let output = render_sized(&app, 80, 24);
    let ends = |text: &str| {
        let row = output.lines().find(|row| row.contains(text)).unwrap();
        row.trim_end_matches('│').to_string()
    };
    for (story, end) in [
        ("3 days", "    3d"),
        ("364 days", " ~364d"),
        ("800 days", "    2y"),
    ] {
        assert!(ends(story).ends_with(end), "{output}");
    }
}

#[test]
fn the_layout_changes_only_with_the_size() {
    let corners = |app: &App| -> Vec<Vec<(u16, u16)>> {
        SIZES
            .into_iter()
            .map(|(width, height)| {
                let buffer = draw(app, width, height);
                let cells = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
                let is_corner = |place: &(u16, u16)| "┌┐└┘".contains(buffer[*place].symbol());
                cells.filter(is_corner).collect()
            })
            .collect()
    };
    for weather_expanded in [false, true] {
        let mut app = full_app();
        app.weather_expanded = weather_expanded;
        let before = corners(&app);
        app.news_next();
        app.news[1].item.headline = "Short".to_string();
        app.news[1].item.location = Some("Boston, MA".to_string());
        let error = "An error too long for the title of any panel here".to_string();
        app.errors.stocks = Some(error.clone());
        app.errors.weather = Some(error);
        app.fetching = true;
        // Not the bottom border, which says other things
        assert_eq!(corners(&app), before);
        app.weather = None;
        assert_eq!(corners(&app), before);
        app.news.clear();
        assert_eq!(corners(&app), before);
    }
}

#[test]
fn expanded_weather_covers_nothing() {
    let mut app = full_app();
    app.weather_expanded = true;
    for (width, height) in SIZES {
        let output = render_sized(&app, width, height);
        assert_shows(&output, &["SPY", "DIA", "WEATHER", "Humidity"]);
    }

    // Nor do a long alert on a low terminal and many stocks on a narrow one
    app.weather.as_mut().unwrap().alerts = Alerts::Active(Alert {
        title: "Flood Warning".to_string(),
        description: "The river rises. ".repeat(60),
        severity: "Severe".to_string(),
    });
    app.stocks = (0..20).map(|n| stock(&format!("S{n}"), 1.0, 0.0)).collect();
    for (width, height) in SIZES.into_iter().chain([(80, 16), (100, 24), (100, 16)]) {
        let output = render_sized(&app, width, height);
        assert_shows(&output, &["NEWS", " Story 00", "Flood Warning", "S0 "]);
        if width >= 100 {
            assert_shows(&output, &["STORY"]);
        }
    }
    // The alert goes on, and says so
    assert_shows(&render_sized(&app, 80, 24), &[" … ┘"]);
}

#[test]
fn an_open_alert_is_shown_to_its_end_at_every_width() {
    let mut app = full_app();
    app.weather_expanded = true;
    app.weather.as_mut().unwrap().alerts = Alerts::Active(Alert {
        title: "Extraordinarily Dangerous Thunderstorm Warning".to_string(),
        description: "Take extraordinary precautions immediately and stay far away from \
                      every window until the evening is OVER"
            .to_string(),
        severity: "Extreme".to_string(),
    });
    app.news[0].item.location = Some("Rome".to_string());
    app.set_story_weather("Rome", Ok(weather("Rome", "Rain")));
    for width in 30..=130 {
        let output = render_sized(&app, width, 60);
        assert_shows(&output, &["OVER", "Story: Rome", "Updated"]);
    }
}

#[test]
fn panels_change_place_at_their_limits() {
    let app = full_app();
    // Whether the story and the weather have a panel, and whether the story is beside the stocks
    let panels = |width, height| {
        let output = render_sized(&app, width, height);
        let has = |title: &str| output.contains(title);
        let mut rows = output.lines();
        let beside = rows.any(|row| row.contains(" STORY ") && row.contains(" STOCKS "));
        (has(" STORY "), has(" WEATHER "), beside)
    };
    assert_eq!(panels(59, 29), (false, false, false));
    assert_eq!(panels(59, 30), (true, false, false));
    assert_eq!(panels(60, 29), (false, true, false));
    assert_eq!(panels(99, 30), (true, true, false));
    assert_eq!(panels(100, 29), (true, true, true));
}

#[test]
fn a_very_low_terminal_has_no_empty_boxes() {
    for height in 1..=12 {
        let output = render_sized(&full_app(), 80, height);
        let rows: Vec<&str> = output.lines().collect();
        let is_empty_box = |pair: &[&str]| pair[0].contains("┌ STOCKS") && pair[1].contains('└');
        assert!(!rows.windows(2).any(is_empty_box), "{output}");
        if height > 3 {
            assert_shows(&output, &["Story 00"]);
        }
    }
}

// ── Modals ──

#[test]
fn stock_browser_shows_list_filter_and_help() {
    let mut app = empty_app();
    app.open_stock_browser();
    // Wide enough that the help text isn't truncated by the 50%-width modal
    assert_shows(
        &render_sized(&app, 160, 40),
        &[
            "Edit Watchlist",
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
    let render_all = |expanded, browser, help| {
        let mut app = app_with_data();
        app.open_stock_browser();
        let error = Some("An error too long for the title of a small panel".to_string());
        app.errors.news = error.clone();
        app.errors.stocks = error.clone();
        app.errors.weather = error.clone();
        app.stock_browser.error = error;
        app.weather_expanded = expanded;
        app.stock_browser_open = browser;
        app.help_open = help;
        // Every height up to where all parts fit, at widths around each layout limit
        for width in [1, 2, 3, 4, 5, 6, 12, 25, 30, 59, 60, 69, 70, 99, 100, 140] {
            for height in (1..=20).chain([27, 28, 40]) {
                draw(&app, width, height);
            }
        }
    };
    std::thread::scope(|scope| {
        for (expanded, browser, help) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (true, true, true),
        ] {
            scope.spawn(move || render_all(expanded, browser, help));
        }
    });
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
        &render_sized(&app, 80, 20),
        &[
            "Help - The Daily Update",
            "Navigation",
            "Switch panels",
            "Jump to today",
            "News",
            "Actions",
            "Refresh all data",
            "Open or close the weather",
            "Open stock browser",
            "Quit application",
            "Show this help",
            "More interests / popularity",
            "Rising / off your interests",
            "Press any key to close",
        ],
    );
    assert_shows(&render_sized(&app, 80, 12), &["Press any key to close"]);
    assert_shows(
        &render_sized(&app, 45, 31),
        &["For you, rising, latest, projects│"],
    );
}

#[test]
fn weather_errors_are_shown() {
    let mut app = empty_app();
    app.errors.weather = Some("HTTP 401".to_string());
    assert_shows(&render(&app), &["WEATHER ⚠ HTTP 401"]);
    assert_shows(&render_sized(&app, 50, 30), &["[w] error"]);
    app.weather_expanded = true;
    assert_shows(&render(&app), &["⚠ HTTP 401"]);
}

#[test]
fn collapsed_weather_fits_long_city_names() {
    let mut app = empty_app();
    app.weather = Some(WeatherData {
        alerts: alert("Flood Warning"),
        ..weather("San Francisco", "Clear")
    });
    assert_shows(&render(&app), &["San Francisco 72°F", "⚠ Flood Warning"]);

    // An error must not hide that there is an alert
    app.errors.weather = Some("An error that takes more than one line".to_string());
    assert_shows(&render_sized(&app, 80, 24), &["⚠ ☀ San Francisco"]);
}

#[test]
fn stocks_without_room_are_counted() {
    let mut app = empty_app();
    app.stocks = (0..8).map(|i| stock(&format!("S{i}"), 1.0, 0.0)).collect();
    assert_shows(&render(&app), &["S0", "S7"]);
    assert_shows(&render_sized(&app, 45, 16), &["S0", "+5 more"]);
    app.weather = Some(weather("A town with a name that is far too long", "Clear"));
    assert_shows(&render_sized(&app, 45, 16), &["A town", " +5 more ┘"]);

    app.stocks = (0..30).map(|i| stock(&format!("S{i}"), 1.0, 0.0)).collect();
    // Two columns of three
    assert_shows(&render_sized(&app, 80, 24), &["S5 ", "+24 more"]);
}

#[test]
fn six_stocks_are_in_sight_on_every_usual_terminal() {
    let mut app = full_app();
    app.stocks = (0..6).map(|i| stock(&format!("S{i}"), 1.0, 0.0)).collect();
    for (width, height) in SIZES.into_iter().chain([(100, 24), (107, 24), (108, 24)]) {
        assert_shows(&render_sized(&app, width, height), &["S0 ", "S5 "]);
    }
}

#[test]
fn prices_that_did_not_change_or_are_unknown_say_so() {
    let mut app = empty_app();
    let unknown = StockData {
        price: None,
        change_percent: None,
        ..create_test_stock_data("NONE")
    };
    app.stocks = vec![stock("SAME", 12.5, 0.0), unknown];
    assert_shows(
        &render(&app),
        &["SAME      12.50   0.00% ─", "NONE        N/A     N/A"],
    );
}

#[test]
fn stocks_in_two_columns_stay_apart() {
    let mut app = empty_app();
    let named = |i| StockData {
        name: Some("A company with a very long name".to_string()),
        ..stock(&format!("S{i}"), 1.0, 0.0)
    };
    app.stocks = (0..6).map(named).collect();
    for (width, second_column) in [(80, "  S3 "), (90, "  S3 "), (120, "  S5 ")] {
        let output = render_sized(&app, width, 24);
        assert_shows(&output, &["S0", second_column, "S5"]);
    }
}

#[test]
fn a_failed_alert_check_is_visible() {
    let mut app = empty_app();
    app.weather = Some(WeatherData {
        alerts: Alerts::Unknown,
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

#[test]
fn long_errors_are_wrapped_inside_the_panel() {
    let mut app = app_with_data();
    let error = "Not saved: the first part is long enough to fill the title, and this is the end";
    app.errors.news = Some(error.to_string());
    app.open_stock_browser();
    app.stock_browser.error = Some(error.to_string());

    let output = render_sized(&app, 70, 40);
    assert_eq!(output.matches("this is the end").count(), 2, "{output}");
    assert_shows(&output, &["Tech stocks rally", "[x] SPY"]);
}

#[test]
fn many_errors_are_listed_and_counted() {
    let mut app = app_with_data();
    for n in 1..=9 {
        let error = "HTTP 503 Service Unavailable".to_string();
        app.errors.connectors.insert(format!("site {n}"), error);
    }
    let output = render_sized(&app, 100, 24);
    assert_shows(
        &output,
        &[
            "⚠ 9 problems",
            "⚠ site 1: HTTP 503 Service Unavailable ",
            "⚠ site 2",
            "Tech stocks rally",
        ],
    );
}

#[test]
fn the_status_bar_is_the_last_line_of_a_tall_terminal() {
    let output = render_sized(&empty_app(), 120, 90);
    assert_shows(output.lines().last().unwrap(), &["[q] Quit"]);
}

#[test]
fn a_day_that_failed_to_load_is_not_called_empty() {
    let mut app = empty_app();
    app.date_prev();
    app.errors.past_news = Some("News not loaded: disk error".to_string());
    let output = render(&app);
    assert_shows(&output, &["⚠ News not loaded", "could not be loaded"]);
    assert!(!output.contains("No headlines were saved"));
}

#[test]
fn the_selected_storys_weather_is_a_line_in_the_expanded_view() {
    let mut app = app_with_data();
    app.news[0].item.location = Some("Boston, MA".to_string());
    assert!(!render(&app).contains("Story:"), "collapsed");

    app.weather_expanded = true;
    assert_shows(&render(&app), &["New York", "Story: Boston, MA loading"]);

    app.set_story_weather("Boston, MA", Ok(weather("Boston", "Rain")));
    assert_shows(&render(&app), &["New York", "Story: Boston, MA 72°F, Rain"]);
    assert!(!render(&app).contains("alerts?"));

    let unchecked = WeatherData {
        alerts: Alerts::Unknown,
        ..weather("Boston", "Rain")
    };
    app.set_story_weather("Boston, MA", Ok(unchecked));
    assert_shows(&render(&app), &["Story: Boston, MA 72°F, Rain  alerts?"]);

    // The story's city comes before the text of an alert here, which can be long
    app.weather.as_mut().unwrap().alerts = alert("Heat Advisory");
    let warned = WeatherData {
        alerts: alert("Flood Warning"),
        ..weather("Boston", "Rain")
    };
    app.set_story_weather("Boston, MA", Ok(warned));
    let output = render(&app);
    assert_shows(&output, &["Story: Boston, MA 72°F, Rain  ⚠ Flood Warning"]);
    assert!(output.find("Story: Boston") < output.find("Heat Advisory"));
    app.weather.as_mut().unwrap().alerts = Alerts::None;

    app.set_story_weather("Boston, MA", Err("Could not connect".to_string()));
    assert_shows(
        &render(&app),
        &["Boston, MA unavailable: Could not connect"],
    );

    app.news_next();
    assert!(!render(&app).contains("Story:"), "no city");
}

#[test]
fn selections_and_price_changes_are_coloured() {
    let mut app = app_with_data();
    app.news_next();
    let row_of = |buffer: &Buffer, text: &str| {
        (0..40)
            .find(|&y| {
                let row: String = (0..120).map(|x| buffer[(x, y)].symbol()).collect();
                row.contains(text)
            })
            .unwrap_or_else(|| panic!("missing {text}"))
    };
    let colour_of = |buffer: &Buffer, symbol: &str| {
        let cell = buffer.content().iter().find(|cell| cell.symbol() == symbol);
        cell.unwrap().fg
    };

    let buffer = draw(&app, 120, 40);
    assert_eq!(buffer[(10, row_of(&buffer, "Fed holds"))].bg, Color::Cyan);
    assert_ne!(buffer[(10, row_of(&buffer, "Tech stocks"))].bg, Color::Cyan);
    assert_eq!(colour_of(&buffer, "▲"), Color::Green);
    assert_eq!(colour_of(&buffer, "▼"), Color::Red);

    app.open_stock_browser();
    app.stock_browser_next();
    let buffer = draw(&app, 120, 40);
    assert_eq!(buffer[(40, row_of(&buffer, "[x] QQQ"))].bg, Color::DarkGray);
    assert_ne!(buffer[(40, row_of(&buffer, "[x] SPY"))].bg, Color::DarkGray);
}
