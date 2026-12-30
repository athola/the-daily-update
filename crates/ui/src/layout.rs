//! Main layout composition

use ratatui::{
    layout::{Constraint, Layout, Rect},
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

pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();

    let [news, stocks, status] = Layout::vertical([
        Constraint::Fill(10),
        Constraint::Fill(9),
        Constraint::Length(1),
    ])
    .areas(area);

    render_news_panel(frame, app, news);
    render_stocks_panel(frame, app, stocks);
    render_status_bar(frame, app, status);

    // Floats over the stocks
    render_weather_widget(frame, app, stocks);

    if app.stock_browser_open {
        render_stock_browser(frame, app, area);
    }

    if app.help_open {
        render_help_overlay(frame, app, area);
    }
}

fn render_status_bar(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![];

    if app.fetching {
        spans.push(Span::styled("Refreshing...", Color::Cyan));
        spans.push(Span::raw(" | "));
    }

    let date_display = match app.selected_date {
        None => "Today".to_string(),
        Some(date) => date.strftime("%a %b %d").to_string(),
    };

    spans.push(Span::styled("◀ ", Color::DarkGray));
    spans.push(Span::styled(
        format!(" {} ", date_display),
        Style::default().fg(Color::White).bg(Color::DarkGray),
    ));
    spans.push(Span::styled(" ▶", Color::DarkGray));
    spans.push(Span::raw(" | "));

    // A narrow terminal cuts off the end, so what helps most comes first
    let keybinds = if app.config.general.vim_mode {
        "[?] Help  [q] Quit  [m] View  [c] Source  [r] Refresh  [j/k] Nav  [h/l] Date"
    } else {
        "[?] Help  [q] Quit  [m] View  [c] Source  [r] Refresh  [↑/↓] Nav  [←/→] Date"
    };

    spans.push(Span::styled(keybinds, Color::DarkGray));

    let status = Paragraph::new(Line::from(spans));
    frame.render_widget(status, area);
}

/// Draw a bordered panel, highlighted when active, and return the area left for content.
///
/// Errors that fit go in the title. Longer ones are listed at the top of the panel, and
/// the title counts them, as the panel can be too low for all.
pub(crate) fn render_panel(
    frame: &mut Frame,
    area: Rect,
    title: Vec<Span>,
    errors: &[impl AsRef<str>],
    is_active: bool,
) -> Rect {
    let warning = Color::Yellow;
    let border = if is_active {
        Color::Cyan
    } else {
        Color::DarkGray
    };

    let mut title = Line::from(title);
    let errors: Vec<&str> = errors.iter().map(AsRef::as_ref).collect();
    let in_title = Span::styled(format!("⚠ {} ", errors.join("; ")), warning);
    let fits = title.width() + in_title.width() + 2 <= area.width as usize;
    let listed: Vec<Line> = match errors.len() {
        0 => Vec::new(),
        _ if fits => {
            title.push_span(in_title);
            Vec::new()
        }
        count => {
            if count > 1 {
                title.push_span(Span::styled(format!("⚠ {count} problems "), warning));
            }
            let line = |error| Line::styled(format!("⚠ {error}"), warning);
            errors.into_iter().map(line).collect()
        }
    };

    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(border);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    if listed.is_empty() {
        return inner;
    }
    // Half stays for content
    let height = listed
        .iter()
        .map(
            |error| match error.width().div_ceil(inner.width.max(1) as usize) {
                1 => 1,
                // One spare line, because wrapping at words can need it
                lines => lines + 1,
            },
        )
        .sum::<usize>()
        .min(inner.height.div_ceil(2) as usize);
    let [error_area, content] =
        Layout::vertical([Constraint::Length(height as u16), Constraint::Fill(1)]).areas(inner);
    let errors = Paragraph::new(listed).wrap(Wrap { trim: true });
    frame.render_widget(errors, error_area);
    content
}

pub(crate) fn format_or_na<T>(value: Option<T>, format: impl FnOnce(T) -> String) -> String {
    value.map_or_else(|| "N/A".to_string(), format)
}
