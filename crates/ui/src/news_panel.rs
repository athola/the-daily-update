//! News headlines panel

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, ListState},
    Frame,
};

use super::layout::render_panel;
use super::relative_time::format_relative_time;
use app::{App, Panel};

/// Render the news panel
pub fn render_news_panel(frame: &mut Frame, app: &App, area: Rect) {
    let is_active = app.active_panel == Panel::News;

    // Build title with status
    let mut title_parts = vec![Span::raw(" NEWS ")];

    if app.fetching {
        title_parts.push(Span::styled(
            "[Refreshing...] ",
            Style::default().fg(Color::Cyan),
        ));
    }

    let content = render_panel(frame, area, title_parts, app.errors.news_panel(), is_active);

    // Build list items
    let items: Vec<ListItem> = if app.news.is_empty() {
        let text = if app.errors.past_news.is_some() {
            "  The headlines for this day could not be loaded."
        } else if app.selected_date.is_some() {
            "  No headlines were saved for this day."
        } else {
            "  No news available. Press 'r' to refresh."
        };
        vec![ListItem::new(Line::from(vec![Span::styled(
            text,
            Style::default().fg(Color::DarkGray),
        )]))]
    } else {
        app.news
            .iter()
            .map(|item| {
                let source = item.source.as_deref().unwrap_or("Unknown");
                let time = format_relative_time(item.published_at);

                let line = Line::from(vec![
                    Span::raw("  • "),
                    Span::styled(&item.headline, Style::default().fg(Color::White)),
                    Span::raw(" "),
                    Span::styled(
                        format!("({}, {})", source, time),
                        Style::default().fg(Color::DarkGray),
                    ),
                ]);

                ListItem::new(line)
            })
            .collect()
    };

    let list = List::new(items)
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    let mut state = ListState::default();
    state.select(Some(app.news_selected));

    frame.render_stateful_widget(list, content, &mut state);
}
