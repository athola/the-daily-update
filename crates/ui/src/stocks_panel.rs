//! Stocks watchlist panel

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
    Frame,
};

use super::layout::render_panel;
use super::relative_time::format_relative_time;
use app::{App, Panel};
use data::models::StockData;

const MAX_STOCK_CARDS: usize = 6;

/// Render the stocks panel
pub fn render_stocks_panel(frame: &mut Frame, app: &App, area: Rect) {
    let is_active = app.active_panel == Panel::Stocks;

    // Build title with status
    let mut title_parts = vec![Span::raw(" STOCKS ")];

    if let Some(first_stock) = app.stocks.first() {
        title_parts.push(Span::styled(
            format!(
                "Last updated: {} ",
                format_relative_time(first_stock.fetched_at)
            ),
            Style::default().fg(Color::DarkGray),
        ));
    }

    let hidden = app.stocks.len().saturating_sub(MAX_STOCK_CARDS);
    if hidden > 0 {
        title_parts.push(Span::styled(
            format!("+{} more ", hidden),
            Style::default().fg(Color::DarkGray),
        ));
    }

    let inner = render_panel(
        frame,
        area,
        title_parts,
        app.errors.stocks_panel(),
        is_active,
    );

    if app.stocks.is_empty() {
        let text = if app.watchlist.is_empty() {
            "No stocks in watchlist. Press 's' to add some."
        } else {
            "No stock prices yet. Press 'r' to refresh."
        };
        let msg = Paragraph::new(text).style(Style::default().fg(Color::DarkGray));
        frame.render_widget(msg, inner);
        return;
    }

    // A row of equally wide cards
    let shown = app.stocks.len().min(MAX_STOCK_CARDS);
    let widths = vec![Constraint::Ratio(1, shown as u32); shown];
    let card_areas = Layout::horizontal(widths).split(inner);
    for (stock, area) in app.stocks.iter().zip(card_areas.iter()) {
        render_stock_card(frame, stock, *area);
    }
}

/// Render a single stock card
fn render_stock_card(frame: &mut Frame, stock: &StockData, area: Rect) {
    let price = stock
        .price
        .map(|p| format!("{:.2}", p))
        .unwrap_or_else(|| "N/A".to_string());

    let (change_str, change_color, arrow) = match stock.change_percent {
        Some(pct) if pct > 0.0 => (format!("+{:.2}%", pct), Color::Green, "▲"),
        Some(pct) if pct < 0.0 => (format!("{:.2}%", pct), Color::Red, "▼"),
        Some(_) => ("0.00%".to_string(), Color::DarkGray, "─"),
        None => ("N/A".to_string(), Color::DarkGray, " "),
    };

    let card = Block::default()
        .title(Span::styled(
            &stock.symbol,
            Style::default().fg(Color::White),
        ))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));

    let inner = card.inner(area);
    frame.render_widget(card, area);

    // Only render content if we have enough space
    if inner.height >= 2 {
        let mut content = vec![
            Line::from(vec![Span::styled(price, Style::default().fg(Color::White))]),
            Line::from(vec![
                Span::styled(change_str, Style::default().fg(change_color)),
                Span::raw(" "),
                Span::styled(arrow, Style::default().fg(change_color)),
            ]),
        ];

        if let Some(name) = stock.company_name() {
            content.push(Line::styled(name, Style::default().fg(Color::DarkGray)));
        }

        let paragraph = Paragraph::new(content);
        frame.render_widget(paragraph, inner);
    }
}
