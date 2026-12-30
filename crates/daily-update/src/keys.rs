//! Keyboard input

use app::App;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// How far one key press shifts the balance between interests and popularity
const VIRALITY_STEP: f64 = 0.1;

/// Apply a key press to the application
pub fn handle_key(app: &mut App, key: KeyEvent) {
    // Windows also reports key releases
    if key.kind == KeyEventKind::Release {
        return;
    }

    // Windows reports AltGr, which types characters such as [ on many keyboards, as both
    let shortcut = key.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT);
    if shortcut == KeyModifiers::CONTROL {
        if key.code == KeyCode::Char('c') {
            app.quit();
        }
    } else if app.help_open {
        // Any key closes help
        app.toggle_help();
    } else if app.stock_browser_open {
        handle_stock_browser_key(app, key.code);
    } else {
        handle_main_key(app, key.code);
    }
}

fn handle_stock_browser_key(app: &mut App, code: KeyCode) {
    match code {
        KeyCode::Esc => app.close_stock_browser(),
        KeyCode::Enter => app.save_stock_browser(),
        KeyCode::Up => app.stock_browser_prev(),
        KeyCode::Down => app.stock_browser_next(),
        KeyCode::Char(' ') => app.stock_browser_toggle(),
        KeyCode::Backspace => app.stock_browser_backspace(),
        // The rest always filters, even j and k in vim mode: "JPM" and "BRK-B" must be typeable
        KeyCode::Char(c) => app.stock_browser_type(c),
        _ => {}
    }
}

fn handle_main_key(app: &mut App, code: KeyCode) {
    let vim_mode = app.config.general.vim_mode;
    match code {
        KeyCode::Char('q') => app.quit(),
        KeyCode::Char('r') => app.refresh(),
        KeyCode::Char('w') => app.toggle_weather(),
        KeyCode::Char('s') => app.open_stock_browser(),
        KeyCode::Char('?') => app.toggle_help(),
        // Two panels, so forward and back are the same
        KeyCode::Tab | KeyCode::BackTab => app.next_panel(),

        // Date navigation
        KeyCode::Left => app.date_prev(),
        KeyCode::Right => app.date_next(),
        KeyCode::Char('h') if vim_mode => app.date_prev(),
        KeyCode::Char('l') if vim_mode => app.date_next(),
        KeyCode::Char('d') => app.date_today(),

        // Order of the news
        KeyCode::Char('m') => app.next_view(),
        KeyCode::Char('c') => app.next_connector(),
        KeyCode::Char('[') => app.shift_virality(-VIRALITY_STEP),
        KeyCode::Char(']') => app.shift_virality(VIRALITY_STEP),

        // Headline selection
        KeyCode::Up => app.news_prev(),
        KeyCode::Down => app.news_next(),
        KeyCode::Char('j') if vim_mode => app.news_next(),
        KeyCode::Char('k') if vim_mode => app.news_prev(),

        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::feed::ConnectorConfig;
    use config::settings::Config;
    use data::db::Database;
    use data::test_helpers::create_test_news_item;
    use jiff::tz::TimeZone;
    use ranking::View;

    /// Without an API key this connector is never built, so a refresh started here makes
    /// no network requests
    fn test_app() -> App {
        let config = Config {
            connectors: vec![ConnectorConfig::new("newsapi")],
            ..Config::default()
        };
        App::new(config, Database::in_memory().unwrap(), TimeZone::UTC)
    }

    fn press(app: &mut App, code: KeyCode) {
        handle_key(app, KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn ctrl_c_quits_from_every_state() {
        for open in [None, Some('?'), Some('s')] {
            let mut app = test_app();
            if let Some(key) = open {
                press(&mut app, KeyCode::Char(key));
            }
            handle_key(
                &mut app,
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            );
            assert!(!app.is_running());
        }
    }

    #[test]
    fn characters_typed_with_alt_gr_are_not_shortcuts() {
        let mut app = test_app();
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        handle_key(&mut app, KeyEvent::new(KeyCode::Char(']'), alt_gr));
        assert!(app.virality() > 0.55);
    }

    #[test]
    fn key_releases_are_ignored() {
        let mut app = test_app();
        press(&mut app, KeyCode::Char('?'));
        handle_key(
            &mut app,
            KeyEvent::new_with_kind(
                KeyCode::Char('?'),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            ),
        );
        assert!(app.help_open);
    }

    #[test]
    fn r_does_not_restart_a_running_refresh() {
        let mut app = test_app();
        app.fetching = true;
        // Starting a fetch would panic here, because there is no async runtime
        press(&mut app, KeyCode::Char('r'));

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        app.fetching = false;
        press(&mut app, KeyCode::Char('r'));
        assert!(app.fetching);
    }

    #[test]
    fn letters_filter_the_stock_browser_even_in_vim_mode() {
        let mut app = test_app();
        app.config.general.vim_mode = true;
        press(&mut app, KeyCode::Char('s'));
        for key in "jkq".chars() {
            press(&mut app, KeyCode::Char(key));
        }
        assert_eq!(app.stock_browser.filter, "jkq");
        for _ in 0..3 {
            press(&mut app, KeyCode::Backspace);
        }
        for key in "s&p".chars() {
            press(&mut app, KeyCode::Char(key));
        }
        assert_eq!(app.stock_browser.filter, "s&p");
        assert!(app.is_running());

        press(&mut app, KeyCode::Esc);
        assert!(!app.stock_browser_open);
    }

    #[test]
    fn vim_keys_work_only_in_vim_mode() {
        let mut app = test_app();
        press(&mut app, KeyCode::Char('h'));
        assert!(app.selected_date.is_none());
        app.config.general.vim_mode = true;
        press(&mut app, KeyCode::Char('h'));
        assert!(app.selected_date.is_some());
        press(&mut app, KeyCode::Char('d'));
        assert!(app.selected_date.is_none());
    }

    #[test]
    fn main_keys_do_what_the_help_says() {
        let mut app = test_app();
        app.config.general.vim_mode = true;
        app.news = ["a", "b", "c"]
            .map(|h| create_test_news_item(h).into())
            .into();

        for (code, selected) in [
            (KeyCode::Down, 1),
            (KeyCode::Char('j'), 2),
            (KeyCode::Up, 1),
            (KeyCode::Char('k'), 0),
        ] {
            press(&mut app, code);
            assert_eq!(app.news_selected, selected, "{code:?}");
        }

        let today = app.effective_date();
        for (code, days_back) in [
            (KeyCode::Left, 1),
            (KeyCode::Char('h'), 2),
            (KeyCode::Right, 1),
            (KeyCode::Char('l'), 0),
        ] {
            press(&mut app, code);
            let shown = (today - app.effective_date()).get_days();
            assert_eq!(shown, days_back, "{code:?}");
        }

        let percent = |app: &App| (app.virality() * 100.0).round();
        press(&mut app, KeyCode::Char(']'));
        assert_eq!(percent(&app), 60.0);
        press(&mut app, KeyCode::Char('['));
        assert_eq!(percent(&app), 50.0);
        press(&mut app, KeyCode::Char('m'));
        assert_eq!(app.view, View::Rising);
        press(&mut app, KeyCode::Char('c'));
        assert_eq!(app.connector.as_deref(), Some("newsapi"));

        for code in [KeyCode::Tab, KeyCode::BackTab] {
            let before = app.active_panel;
            press(&mut app, code);
            assert_ne!(app.active_panel, before, "{code:?}");
        }

        press(&mut app, KeyCode::Char('w'));
        assert!(app.weather_expanded);
        press(&mut app, KeyCode::Char('w'));
        assert!(!app.weather_expanded);
        press(&mut app, KeyCode::Char('?'));
        assert!(app.help_open);
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.help_open && app.is_running(), "closes help only");
        press(&mut app, KeyCode::Char('q'));
        assert!(!app.is_running());
    }

    #[test]
    fn a_stock_can_be_found_ticked_and_saved() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let _guard = runtime.enter();
        let mut app = test_app();
        press(&mut app, KeyCode::Char('s'));
        press(&mut app, KeyCode::Down);
        assert_eq!(app.stock_browser.selected, 1);
        press(&mut app, KeyCode::Up);
        assert_eq!(app.stock_browser.selected, 0);

        for key in "aaplx".chars() {
            press(&mut app, KeyCode::Char(key));
        }
        press(&mut app, KeyCode::Backspace);
        press(&mut app, KeyCode::Char(' '));
        press(&mut app, KeyCode::Enter);
        assert!(!app.stock_browser_open);
        assert_eq!(app.watchlist, ["SPY", "QQQ", "DIA", "AAPL"]);
    }
}
