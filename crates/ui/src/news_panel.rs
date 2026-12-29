//! News headlines panel

use ranking::{Ranked, View};
use ratatui::{
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{List, ListItem, ListState, Paragraph},
    Frame,
};

use super::layout::render_panel;
use super::relative_time::format_relative_time;
use app::{App, Panel};

/// Below this height every line goes to headlines
const MIN_HEIGHT_FOR_REASONS: u16 = 4;

/// Render the news panel
pub fn render_news_panel(frame: &mut Frame, app: &App, area: Rect) {
    let is_active = app.active_panel == Panel::News;

    // Build title with status
    let mut title_parts = vec![
        Span::raw(" NEWS "),
        Span::styled(order(app), Style::default().fg(Color::DarkGray)),
    ];

    if app.fetching {
        title_parts.push(Span::styled(
            "[Refreshing...] ",
            Style::default().fg(Color::Cyan),
        ));
    }

    let error = app.errors.news_panel();
    let mut content = render_panel(frame, area, title_parts, error.as_deref(), is_active);
    if let Some(selected) = app.news.get(app.news_selected) {
        if content.height >= MIN_HEIGHT_FOR_REASONS {
            let [list, reasons] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(content);
            let line = Line::styled(
                format!("  {}", selected.reasons()),
                Style::default().fg(Color::DarkGray),
            );
            frame.render_widget(Paragraph::new(line), reasons);
            content = list;
        }
    }

    // Build list items
    let items: Vec<ListItem> = if app.news.is_empty() {
        let text = if app.errors.past_news.is_some() {
            "  The headlines for this day could not be loaded."
        } else if app.selected_date.is_some() {
            "  No headlines were saved for this day."
        } else if !app.config.connectors.iter().any(|c| c.enabled) {
            "  No sources. Add [[connectors]] to the config file."
        } else if app.view == View::Projects {
            "  No current stories fit your GitHub projects."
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
            .map(|ranked| ListItem::new(row(ranked)))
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

/// Say how the news is ordered and which connector it is limited to
fn order(app: &App) -> String {
    let view = match app.view {
        View::ForYou => format!("For you, {:.0}% popularity", app.virality() * 100.0),
        View::Projects => format!("Your projects, {:.0}% popularity", app.virality() * 100.0),
        View::Rising => "Rising".to_string(),
        View::Latest => "Latest".to_string(),
    };
    match &app.connector {
        Some(connector) => format!("{view}, only {connector} "),
        None => format!("{view} "),
    }
}

fn row(ranked: &Ranked) -> Line<'_> {
    let item = &ranked.item;
    let (marker, colour) = if ranked.rising {
        ("↑", Color::Yellow)
    } else if ranked.discovery {
        ("◇", Color::Magenta)
    } else {
        ("•", Color::Reset)
    };

    let source = item.source.as_deref().unwrap_or(&item.connector);
    let mut details = vec![source.to_string()];
    if let Some(score) = item.score {
        details.push(counted(score, "point"));
    }
    if let Some(comments) = item.comments {
        details.push(counted(comments, "comment"));
    }
    details.push(format_relative_time(item.published_at));

    Line::from(vec![
        Span::styled(format!("  {marker} "), Style::default().fg(colour)),
        Span::styled(&item.headline, Style::default().fg(Color::White)),
        Span::styled(
            format!(" ({})", details.join(", ")),
            Style::default().fg(Color::DarkGray),
        ),
    ])
}

fn counted(count: u32, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}
