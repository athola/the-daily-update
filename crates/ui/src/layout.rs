//! Main layout composition

use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

use app::App;

use super::help_overlay::render_help_overlay;
use super::news_panel::render_news_panel;
use super::stock_browser::render_stock_browser;
use super::stocks_panel::render_stocks_panel;
use super::weather_widget::render_weather_widget;

/// Render the main layout
pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();

    // Main vertical split: News (top), Stocks (bottom)
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(50), // News panel
            Constraint::Percentage(45), // Stocks panel
            Constraint::Length(1),      // Status bar
        ])
        .split(area);

    // Render main panels
    render_news_panel(frame, app, chunks[0]);
    render_stocks_panel(frame, app, chunks[1]);
    render_status_bar(frame, app, chunks[2]);

    // Render weather widget (floating, bottom-left of stocks area)
    render_weather_widget(frame, app, chunks[1]);

    // Render modal overlays if active
    if app.stock_browser_open {
        render_stock_browser(frame, app, area);
    }

    // Help overlay
    if app.help_open {
        render_help_overlay(frame, app, area);
    }
}

/// Render the status bar
fn render_status_bar(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![];

    // Fetching indicator
    if app.fetching {
        spans.push(Span::styled(
            "Refreshing...",
            Style::default().fg(Color::Cyan),
        ));
        spans.push(Span::raw(" | "));
    }

    // Date selector
    let date_display = match app.selected_date {
        None => "Today".to_string(),
        Some(date) => date.format("%a %b %d").to_string(),
    };

    spans.push(Span::styled("◀ ", Style::default().fg(Color::DarkGray)));
    spans.push(Span::styled(
        format!(" {} ", date_display),
        Style::default().fg(Color::White).bg(Color::DarkGray),
    ));
    spans.push(Span::styled(" ▶", Style::default().fg(Color::DarkGray)));
    spans.push(Span::raw(" | "));

    // Keybindings
    let keybinds = if app.config.general.vim_mode {
        "[h/l] Date  [j/k] Nav  [m] View  [c] Source  [r] Refresh  [?] Help  [q] Quit"
    } else {
        "[←/→] Date  [↑/↓] Nav  [m] View  [c] Source  [r] Refresh  [?] Help  [q] Quit"
    };

    spans.push(Span::styled(keybinds, Style::default().fg(Color::DarkGray)));

    let status = Paragraph::new(Line::from(spans));
    frame.render_widget(status, area);
}

/// Draw a bordered panel, highlighted when active, and return the area left for content.
///
/// A short error goes in the title. A longer one is wrapped at the top of the panel, as
/// the title would cut it off.
pub(crate) fn render_panel(
    frame: &mut Frame,
    area: Rect,
    title: Vec<Span>,
    error: Option<&str>,
    is_active: bool,
) -> Rect {
    let warning = Style::default().fg(Color::Yellow);
    let border = if is_active {
        Color::Cyan
    } else {
        Color::DarkGray
    };

    let mut title = Line::from(title);
    let error = error.map(|error| Line::styled(format!("⚠ {error} "), warning));
    let fits = |error: &Line| title.width() + error.width() + 2 <= area.width as usize;
    let mut wrapped = None;
    match error {
        Some(error) if fits(&error) => {
            title.extend(error.spans.into_iter().map(|s| s.style(warning)))
        }
        error => wrapped = error,
    }

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(error) = wrapped else {
        return inner;
    };
    // One spare line, because wrapping at words can need it. Half stays for content.
    let lines = error.width().div_ceil(inner.width.max(1) as usize) + 1;
    let height = (lines as u16).min(inner.height.div_ceil(2));
    let [error_area, content] =
        Layout::vertical([Constraint::Length(height), Constraint::Fill(1)]).areas(inner);
    frame.render_widget(Paragraph::new(error).wrap(Wrap { trim: true }), error_area);
    content
}

/// Calculate the area for a centered modal
pub(crate) fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let centered = |percent: u16| {
        let margin = Constraint::Percentage((100 - percent) / 2);
        [margin, Constraint::Percentage(percent), margin]
    };
    let [_, row, _] = Layout::vertical(centered(percent_y)).areas(area);
    let [_, modal, _] = Layout::horizontal(centered(percent_x)).areas(row);
    modal
}
