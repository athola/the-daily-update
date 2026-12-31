//! Stocks watchlist panel

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::Color,
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};

use super::layout::{format_or_na, render_on_bottom_border, render_panel, BORDERS};
use super::relative_time::format_relative_time;
use app::{App, Panel};
use data::models::StockData;

/// Cells for a symbol, a price and a change
const COLUMN: u16 = 25;
const GAP: u16 = 2;
/// One column with company names, which a very wide screen has more room for
const SHORT_NAMES: u16 = 42;
const LONG_NAMES: u16 = 60;
const VERY_WIDE: u16 = 160;

/// Before the panels were as large as their content, this many were in sight at every size
const ALWAYS_SHOWN: usize = 6;

fn columns_in(width: u16) -> u16 {
    ((width + GAP) / (COLUMN + GAP)).max(1)
}

fn count(app: &App) -> usize {
    app.watchlist.len().max(app.stocks.len())
}

/// How many rows the first stocks need in a panel of this width
pub(crate) fn stock_rows(app: &App, width: u16) -> u16 {
    let columns = columns_in(width.saturating_sub(BORDERS));
    (count(app).min(ALWAYS_SHOWN) as u16).div_ceil(columns)
}

/// The width that shows the whole watchlist, or the company names if one column is enough
pub(crate) fn stocks_width(app: &App, strip: Rect) -> u16 {
    let rows = strip.height.saturating_sub(BORDERS).max(1) as usize;
    match count(app).div_ceil(rows) {
        0 | 1 if strip.width >= VERY_WIDE => LONG_NAMES,
        0 | 1 => SHORT_NAMES,
        columns => (columns as u16).saturating_mul(COLUMN + GAP),
    }
}

/// Returns how many cells at the right of the bottom border are taken
pub(crate) fn render_stocks_panel(frame: &mut Frame, app: &App, area: Rect) -> u16 {
    let is_active = app.active_panel == Panel::Stocks;

    let mut title_parts = vec![Span::raw(" STOCKS ")];

    if let Some(first_stock) = app.stocks.first() {
        title_parts.push(Span::styled(
            format!(
                "Last updated: {} ",
                format_relative_time(first_stock.fetched_at)
            ),
            Color::DarkGray,
        ));
    }

    let inner = render_panel(
        frame,
        area,
        title_parts,
        &app.errors.stocks_panel(),
        is_active,
    );

    if app.stocks.is_empty() {
        let text = if app.watchlist.is_empty() {
            "No stocks in watchlist. Press 's' to add some."
        } else {
            "No stock prices yet. Press 'r' to refresh."
        };
        let msg = Paragraph::new(text)
            .style(Color::DarkGray)
            .wrap(Wrap { trim: true });
        frame.render_widget(msg, inner);
        return 0;
    }

    // Down first, then right, like a newspaper
    let rows = inner.height as usize;
    let columns = app.stocks.len().div_ceil(rows.max(1));
    let columns = columns.clamp(1, columns_in(inner.width) as usize);
    let areas = Layout::horizontal(vec![Constraint::Fill(1); columns])
        .spacing(GAP)
        .split(inner);
    for (stocks, area) in app.stocks.chunks(rows.max(1)).zip(areas.iter()) {
        let lines: Vec<Line> = stocks.iter().map(stock_line).collect();
        frame.render_widget(Paragraph::new(lines), *area);
    }

    let hidden = app.stocks.len().saturating_sub(rows * columns);
    if hidden == 0 {
        return 0;
    }
    let more = Line::styled(format!(" +{hidden} more "), Color::DarkGray);
    let taken = more.width() as u16;
    render_on_bottom_border(frame, area, more.right_aligned());
    taken
}

fn stock_line(stock: &StockData) -> Line<'_> {
    let price = format_or_na(stock.price, |p| format!("{p:.2}"));
    let (change, colour) = match stock.change_percent {
        Some(pct) if pct > 0.0 => (format!("+{pct:.2}% ▲"), Color::Green),
        Some(pct) if pct < 0.0 => (format!("{pct:.2}% ▼"), Color::Red),
        Some(_) => ("0.00% ─".to_string(), Color::DarkGray),
        None => ("N/A  ".to_string(), Color::DarkGray),
    };
    let mut spans = vec![
        Span::styled(format!("{:<6}", stock.symbol), Color::White),
        Span::raw(format!("{price:>9} ")),
        Span::styled(format!("{change:>9}"), colour),
    ];
    if let Some(name) = stock.company_name() {
        spans.push(Span::styled(format!("  {name}"), Color::DarkGray));
    }
    Line::from(spans)
}
