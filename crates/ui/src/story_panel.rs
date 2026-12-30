//! The selected story in full

use ranking::Ranked;
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};

use super::layout::render_panel;
use super::relative_time::format_relative_time;
use app::App;

pub(crate) fn render_story_panel(frame: &mut Frame, app: &App, area: Rect) {
    let no_errors: [&str; 0] = [];
    let content = render_panel(frame, area, vec![Span::raw(" STORY ")], &no_errors, false);
    let lines = match app.news.get(app.news_selected) {
        Some(selected) => story_lines(selected),
        None => vec![Line::styled("No story selected", Color::DarkGray)],
    };
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), content);
}

/// The most important first, because a long headline pushes the end out
fn story_lines(ranked: &Ranked) -> Vec<Line<'_>> {
    let headline = Style::from(Color::White).add_modifier(Modifier::BOLD);
    let mut lines = vec![
        Line::styled(&ranked.item.headline, headline),
        Line::raw(details(ranked)),
        Line::styled(ranked.reasons(), Color::Cyan),
    ];
    if let Some(url) = &ranked.item.url {
        lines.push(Line::styled(url, Color::DarkGray));
    }
    lines.retain(|line| line.width() > 0);
    lines
}

/// Where a story is from, its numbers and its age
pub(crate) fn details(ranked: &Ranked) -> String {
    let item = &ranked.item;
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
    details.join(" · ")
}

fn counted(count: u32, noun: &str) -> String {
    let plural = if count == 1 { "" } else { "s" };
    format!("{count} {noun}{plural}")
}
