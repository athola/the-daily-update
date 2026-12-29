//! Stock browser modal

use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame,
};

use app::App;

use super::layout::{centered_rect, render_panel};

/// Render the stock browser modal
pub fn render_stock_browser(frame: &mut Frame, app: &App, area: Rect) {
    let modal_area = centered_rect(50, 60, area);
    frame.render_widget(Clear, modal_area);

    let title = vec![Span::raw(" Edit Watchlist ")];
    let error = app.stock_browser.error.as_deref();
    let inner = render_panel(frame, modal_area, title, error, true);

    let [filter, list, help] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(5),
        Constraint::Length(2),
    ])
    .areas(inner);
    render_filter_input(frame, app, filter);
    render_stock_list(frame, app, list);
    render_help(frame, help);
}

/// Render the filter input box
fn render_filter_input(frame: &mut Frame, app: &App, area: Rect) {
    let filter_text = if app.stock_browser.filter.is_empty() {
        "Type to filter..."
    } else {
        &app.stock_browser.filter
    };

    let filter_style = if app.stock_browser.filter.is_empty() {
        Style::default().fg(Color::DarkGray)
    } else {
        Style::default().fg(Color::White)
    };

    let filter_block = Block::default()
        .title(" Filter ")
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));

    let filter_paragraph = Paragraph::new(filter_text)
        .style(filter_style)
        .block(filter_block);

    frame.render_widget(filter_paragraph, area);
}

/// Render the stock list
fn render_stock_list(frame: &mut Frame, app: &App, area: Rect) {
    let filtered_stocks = app.stock_browser.filtered_stocks();

    if filtered_stocks.is_empty() {
        let empty_msg = Paragraph::new("No stocks match your filter")
            .style(Style::default().fg(Color::DarkGray));
        frame.render_widget(empty_msg, area);
        return;
    }

    let items: Vec<ListItem> = filtered_stocks
        .iter()
        .map(|stock| {
            let (checkbox, checkbox_color) = if stock.in_watchlist {
                ("[x]", Color::Green)
            } else {
                ("[ ]", Color::DarkGray)
            };

            let line = Line::from(vec![
                Span::styled(checkbox, Style::default().fg(checkbox_color)),
                Span::raw(" "),
                Span::styled(
                    format!("{:6}", stock.symbol),
                    Style::default().fg(Color::Yellow),
                ),
                Span::raw(" "),
                Span::styled(&stock.name, Style::default().fg(Color::White)),
            ]);

            ListItem::new(line)
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::DarkGray)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        );

    // The state scrolls the list to keep the selection visible
    let mut state = ListState::default().with_selected(Some(app.stock_browser.selected));
    frame.render_stateful_widget(list, area, &mut state);
}

/// Render help text
fn render_help(frame: &mut Frame, area: Rect) {
    let help_text = Line::from(vec![
        Span::styled("[Up/Down]", Style::default().fg(Color::Cyan)),
        Span::raw(" Navigate  "),
        Span::styled("[Space]", Style::default().fg(Color::Cyan)),
        Span::raw(" Toggle  "),
        Span::styled("[Enter]", Style::default().fg(Color::Cyan)),
        Span::raw(" Save  "),
        Span::styled("[Esc]", Style::default().fg(Color::Cyan)),
        Span::raw(" Cancel"),
    ]);

    let help = Paragraph::new(help_text)
        .style(Style::default().fg(Color::DarkGray))
        .wrap(Wrap { trim: true });

    frame.render_widget(help, area);
}
