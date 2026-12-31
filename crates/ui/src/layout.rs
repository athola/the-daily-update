//! Main layout composition

use ratatui::{
    buffer::{Buffer, Cell},
    layout::{Alignment, Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph, Widget, Wrap},
    Frame,
};

use app::App;

use super::help_overlay::render_help_overlay;
use super::news_panel::render_news_panel;
use super::stock_browser::render_stock_browser;
use super::stocks_panel::{render_stocks_panel, stock_rows, stocks_width};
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

/// More than any terminal shows
const MOST_ROWS: usize = 200;
pub(crate) const BORDERS: u16 = 2;
/// The place, a long condition or alert, and the numbers
const WEATHER_WIDTH: u16 = 26;
/// A headline of two lines, the numbers and the reason
const STORY_ROWS: u16 = 4;
/// Beside each other, stocks and the story share the height, and the story has its address too
const LEAST_ROWS_WIDE: u16 = 5;
const LEAST_ROWS: u16 = 3;
/// Two stories and the borders
const LEAST_NEWS: u16 = 4;

/// News takes all the height that the other panels do not need.
///
/// Sizes follow the terminal, the number of stocks and what the user opened, so panels do not
/// move with a refresh or the selection. There are two exceptions: a stock that a headline adds
/// to the watchlist, and a weather alert, or a failed check for one, while the weather is open.
pub fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let [main, status] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(area);

    let wide = area.width >= WIDE;
    let story_height = if !wide && area.height >= TALL {
        STORY_ROWS + BORDERS
    } else {
        0
    };
    let weather_width = if area.width >= MEDIUM && !app.weather_expanded {
        WEATHER_WIDTH
    } else {
        0
    };
    let (most_for_stocks, least_rows) = match wide {
        true => (area.width / 2, LEAST_ROWS_WIDE),
        false => (area.width - weather_width, LEAST_ROWS),
    };
    let strip_height =
        (stock_rows(app, most_for_stocks).max(least_rows) + BORDERS).min(main.height.div_ceil(3));
    let weather_height = if app.weather_expanded {
        // A long alert must not take the last story away
        let left = main
            .height
            .saturating_sub(story_height + strip_height + LEAST_NEWS);
        expanded_weather_height(app, area.width)
            .min(main.height / 2)
            .min(left)
    } else {
        0
    };
    // Borders around nothing help nobody
    let [weather_height, strip_height] =
        [weather_height, strip_height].map(|height| if height > BORDERS { height } else { 0 });
    let [news, story, weather, strip] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(story_height),
        Constraint::Length(weather_height),
        Constraint::Length(strip_height),
    ])
    .areas(main);

    let stocks_width = if wide {
        Constraint::Length(stocks_width(app, strip).min(most_for_stocks))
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
    let taken = render_stocks_panel(frame, app, stocks);
    if app.weather_expanded {
        render_expanded_weather(frame, app, weather);
    } else if weather_width > 0 {
        render_weather_panel(frame, app, strip_weather);
    } else {
        let left = Rect {
            width: stocks.width.saturating_sub(taken),
            ..stocks
        };
        render_on_bottom_border(frame, left, weather_summary(app));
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
    let height = wrapped_height(&listed, inner.width).min(inner.height.div_ceil(2));
    let [error_area, content] =
        Layout::vertical([Constraint::Length(height), Constraint::Fill(1)]).areas(inner);
    let errors = Paragraph::new(listed).wrap(Wrap { trim: true });
    frame.render_widget(errors, error_area);
    content
}

/// How many lines these take when they are wrapped at words
pub(crate) fn wrapped_height(lines: &[Line], width: u16) -> u16 {
    let width = width.max(1);
    // Two rows that follow each other hold more than the width
    let most = |line: &Line| 2 * line.width() / width as usize + 1;
    let most = lines.iter().map(most).sum::<usize>().min(MOST_ROWS);
    // Only Ratatui knows where it breaks lines
    let mut buffer = Buffer::empty(Rect::new(0, 0, width, most as u16));
    let text = Paragraph::new(lines.to_vec()).wrap(Wrap { trim: true });
    text.render(buffer.area, &mut buffer);
    let rows = buffer.content().chunks(width as usize);
    let is_used = |row: &[Cell]| row.iter().any(|cell| cell.symbol() != " ");
    rows.enumerate()
        .filter(|(_, row)| is_used(row))
        .map(|(y, _)| y as u16 + 1)
        .max()
        .unwrap_or(0)
}

pub(crate) fn format_or_na<T>(value: Option<T>, format: impl FnOnce(T) -> String) -> String {
    value.map_or_else(|| "N/A".to_string(), format)
}
