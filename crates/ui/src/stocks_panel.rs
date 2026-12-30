//! Stocks watchlist panel

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::Color,
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};

use super::layout::{format_or_na, render_on_bottom_border, render_panel};
use super::relative_time::format_relative_time;
use app::{App, Panel};
use data::models::StockData;

/// Cells for a symbol, a price and a change
const COLUMN: u16 = 25;
const GAP: u16 = 2;

/// The width that shows the whole watchlist, or the company names if one column is enough
pub(crate) fn stocks_width(app: &App, strip: Rect) -> u16 {
    let rows = strip.height.saturating_sub(2).max(1) as usize;
    let count = app.watchlist.len().max(app.stocks.len());
    match count.div_ceil(rows) {
        0 | 1 if strip.width >= 160 => 60,
        0 | 1 => 42,
        columns => (columns as u16).saturating_mul(COLUMN + GAP),
    }
}

pub(crate) fn render_stocks_panel(frame: &mut Frame, app: &App, area: Rect) {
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
        app.errors.stocks_panel().as_slice(),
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
        return;
    }

    // Down first, then right, like a newspaper
    let rows = inner.height as usize;
    let columns = app.stocks.len().div_ceil(rows.max(1));
    let columns = columns.clamp(1, ((inner.width + GAP) / (COLUMN + GAP)).max(1) as usize);
    let areas = Layout::horizontal(vec![Constraint::Fill(1); columns])
        .spacing(GAP)
        .split(inner);
    for (stocks, area) in app.stocks.chunks(rows.max(1)).zip(areas.iter()) {
        let lines: Vec<Line> = stocks.iter().map(stock_line).collect();
        frame.render_widget(Paragraph::new(lines), *area);
    }

    let hidden = app.stocks.len().saturating_sub(rows * columns);
    if hidden > 0 {
        let more = Line::styled(format!(" +{hidden} more "), Color::DarkGray);
        render_on_bottom_border(frame, area, more.right_aligned());
    }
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
