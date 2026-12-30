//! Main layout composition

use ratatui::{
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Wrap},
    Frame,
};

use app::App;

use super::help_overlay::render_help_overlay;
use super::news_panel::render_news_panel;
use super::stock_browser::render_stock_browser;
use super::stocks_panel::{render_stocks_panel, stocks_width};
use super::story_panel::render_story_panel;
use super::weather_widget::{
    expanded_weather_height, render_expanded_weather, render_weather_panel, weather_summary,
};

/// From this width the selected story, stocks and weather are side by side
const WIDE: u16 = 100;
/// From this width the weather has its own panel beside the stocks
pub(crate) const MEDIUM: u16 = 60;
/// From this height a screen that is not wide has room for the selected story
const TALL: u16 = 30;

/// News takes all the height that the other panels do not need.
///
/// Sizes follow the terminal, the watchlist and what the user opened. They do not follow
/// what was fetched or selected, so panels do not move by themselves. The exception is a
/// weather alert while the weather is open.
pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let [main, status] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);

    let wide = area.width >= WIDE;
    let story_height = if !wide && area.height >= TALL { 6 } else { 0 };
    let weather_height = if app.weather_expanded {
        expanded_weather_height(app, area.width).min(main.height / 2)
    } else {
        0
    };
    let strip_height = if wide { 7 } else { 5 }.min(main.height / 3);
    let [news, story, weather, strip] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(story_height),
        Constraint::Length(weather_height),
        Constraint::Length(strip_height),
    ])
    .areas(main);

    let weather_width = if area.width >= MEDIUM && !app.weather_expanded {
        26
    } else {
        0
    };
    let stocks_width = if wide {
        Constraint::Length(stocks_width(app, strip).min(area.width / 2))
    } else {
        Constraint::Fill(1)
    };
    let [strip_story, stocks, strip_weather] = Layout::horizontal([
        Constraint::Fill(if wide { 1 } else { 0 }),
        stocks_width,
        Constraint::Length(weather_width),
    ])
    .areas(strip);
    let story = if wide { strip_story } else { story };

    render_news_panel(frame, app, news, story.is_empty());
    if !story.is_empty() {
        render_story_panel(frame, app, story);
    }
    render_stocks_panel(frame, app, stocks);
    if app.weather_expanded {
        render_expanded_weather(frame, app, weather);
    } else if weather_width > 0 {
        render_weather_panel(frame, app, strip_weather);
    } else {
        render_on_bottom_border(frame, stocks, weather_summary(app));
    }
    render_status_bar(frame, app, status);

    if app.stock_browser_open {
        render_stock_browser(frame, app, area);
    }

    if app.help_open {
        render_help_overlay(frame, app, area);
    }
}

/// Write into the bottom border of a panel, which costs no line
pub(crate) fn render_on_bottom_border(frame: &mut Frame, panel: Rect, line: Line) {
    if panel.height < 2 {
        return;
    }
    let inside = Rect {
        x: panel.x + 1,
        y: panel.bottom() - 1,
        width: panel.width.saturating_sub(2),
        height: 1,
    };
    // Only as wide as the text, so that the rest of the border stays
    let width = inside.width.min(line.width() as u16);
    let x = match line.alignment {
        Some(Alignment::Right) => inside.right() - width,
        _ => inside.x,
    };
    frame.render_widget(line, Rect { x, width, ..inside });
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
