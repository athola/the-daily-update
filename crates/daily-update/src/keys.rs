//! Keyboard input

use app::App;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

/// Apply a key press to the application
pub fn handle_key(app: &mut App, key: KeyEvent) {
    // Windows also reports key releases
    if key.kind == KeyEventKind::Release {
        return;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) {
        if key.code == KeyCode::Char('c') {
            app.quit();
        }
    } else if app.help_open {
        // Any key closes help
        app.close_help();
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
        // Letters always filter, even j and k in vim mode: "JPM" must be typeable
        KeyCode::Char(c) if c.is_alphanumeric() => app.stock_browser_type(c),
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
    use config::settings::Config;
    use data::db::Database;

    fn test_app() -> App {
        App::new(Config::default(), Database::in_memory().unwrap())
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
}
