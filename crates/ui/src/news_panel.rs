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

pub(crate) fn render_news_panel(frame: &mut Frame, app: &App, area: Rect) {
    let is_active = app.active_panel == Panel::News;

    let mut title_parts = vec![
        Span::raw(" NEWS "),
        Span::styled(order(app), Color::DarkGray),
    ];

    if app.fetching {
        title_parts.push(Span::styled("[Refreshing...] ", Color::Cyan));
    }

    let errors = app.errors.news_panel();
    let mut content = render_panel(frame, area, title_parts, &errors, is_active);
    if let Some(selected) = app.news.get(app.news_selected) {
        if content.height >= MIN_HEIGHT_FOR_REASONS {
            let [list, reasons] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(content);
            let line = Line::styled(format!("  {}", selected.reasons()), Color::DarkGray);
            frame.render_widget(Paragraph::new(line), reasons);
            content = list;
        }
    }

    let items: Vec<ListItem> = if app.news.is_empty() {
        let text = format!("  {}", app.why_no_news());
        vec![ListItem::new(Line::styled(text, Color::DarkGray))]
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
    let age = format_relative_time(item.published_at);
    details.push(if item.dated {
        age
    } else {
        format!("first seen {age}")
    });

    Line::from(vec![
        Span::styled(format!("  {marker} "), colour),
        Span::styled(&item.headline, Color::White),
        Span::styled(format!(" ({})", details.join(", ")), Color::DarkGray),
    ])
}

fn counted(count: u32, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}
