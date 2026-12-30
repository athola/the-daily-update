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
use super::story_panel::details;
use app::{App, Panel};

/// Below this height every line goes to headlines
const MIN_HEIGHT_FOR_REASONS: u16 = 4;

const SELECTION: &str = "▶ ";
const GAP: &str = "  ";

/// `describe_selected` adds a line about the selected story, for a screen without its panel
pub(crate) fn render_news_panel(frame: &mut Frame, app: &App, area: Rect, describe_selected: bool) {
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
        if describe_selected && content.height >= MIN_HEIGHT_FOR_REASONS {
            let [list, reasons] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(content);
            // The reason comes first, because the end can be cut off
            let mut parts = vec![selected.reasons(), details(selected)];
            parts.retain(|part| !part.is_empty());
            let line = Line::styled(format!("  {}", parts.join(" · ")), Color::DarkGray);
            frame.render_widget(Paragraph::new(line), reasons);
            content = list;
        }
    }

    let items: Vec<ListItem> = if app.news.is_empty() {
        let text = format!("  {}", app.why_no_news());
        vec![ListItem::new(Line::styled(text, Color::DarkGray))]
    } else {
        let width = content
            .width
            .saturating_sub(Span::raw(SELECTION).width() as u16);
        let columns = Columns::new(app, width);
        app.news
            .iter()
            .map(|ranked| ListItem::new(columns.row(ranked)))
            .collect()
    };

    let list = List::new(items)
        .highlight_style(
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol(SELECTION);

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

/// Widths of the parts of a row. Zero leaves a part out.
///
/// The parts line up, so that stories can be compared by looking down a column. A headline
/// that is too long is shortened, and what stands after it stays in sight.
struct Columns {
    headline: usize,
    why: usize,
    source: usize,
    score: usize,
    comments: usize,
    age: usize,
}

const MARKER: usize = 2;
/// The eye loses the row when the details are too far from the headline
const MAX_HEADLINE: usize = 90;
const MAX_WHY: usize = 56;

impl Columns {
    fn new(app: &App, width: u16) -> Self {
        let has = |value: fn(&Ranked) -> bool| app.news.iter().any(value);
        let from = |least: u16, column: usize| if width >= least { column } else { 0 };
        let mut columns = Self {
            headline: 0,
            why: from(155, 36),
            source: from(95, 16),
            score: match has(|ranked| ranked.item.score.is_some()) {
                true => from(55, 9),
                false => 0,
            },
            comments: match has(|ranked| ranked.item.comments.is_some()) {
                true => from(115, 10),
                false => 0,
            },
            age: from(25, 4),
        };
        let others = [
            columns.why,
            columns.source,
            columns.score,
            columns.comments,
            columns.age,
        ];
        let taken = others.iter().filter(|width| **width > 0);
        let taken: usize = taken.map(|width| width + GAP.len()).sum();
        columns.headline = (width as usize).saturating_sub(MARKER + taken);
        if columns.why > 0 && columns.headline > MAX_HEADLINE {
            let spare = columns.headline - MAX_HEADLINE;
            columns.headline = MAX_HEADLINE;
            columns.why = MAX_WHY.min(columns.why + spare);
        }
        columns
    }

    fn row(&self, ranked: &Ranked) -> Line<'static> {
        let item = &ranked.item;
        let (marker, colour) = if ranked.rising {
            ("↑", Color::Yellow)
        } else if ranked.discovery {
            ("◇", Color::Magenta)
        } else {
            ("•", Color::Reset)
        };
        let mut spans = vec![
            Span::styled(format!("{marker} "), colour),
            Span::styled(fit(&item.headline, self.headline), Color::White),
        ];

        let source = item.source.as_deref().unwrap_or(&item.connector);
        let count = |count: Option<u32>, unit| {
            count.map_or_else(String::new, |count| format!("{count} {unit}"))
        };
        let age = format_relative_time(item.published_at);
        let age = age.trim_start_matches("just ").trim_end_matches(" ago");
        let quiet = Color::DarkGray;
        for (width, text, colour, right) in [
            (self.why, ranked.reasons(), Color::Cyan, false),
            (self.source, source.to_string(), quiet, false),
            (self.score, count(item.score, "pts"), quiet, true),
            (self.comments, count(item.comments, "cmts"), quiet, true),
            // The day it was first seen is not its date
            (
                self.age,
                if item.dated {
                    age.to_string()
                } else {
                    format!("~{age}")
                },
                quiet,
                true,
            ),
        ] {
            if width == 0 {
                continue;
            }
            let text = if right {
                format!("{text:>width$}")
            } else {
                fit(&text, width)
            };
            spans.push(Span::styled(format!("{GAP}{text}"), colour));
        }
        Line::from(spans)
    }
}

/// Fill or shorten to this many terminal cells. Some characters take two.
fn fit(text: &str, width: usize) -> String {
    let cells = |text: &str| Span::raw(text).width();
    let mut fitted = text.to_string();
    if cells(text) > width {
        fitted.clear();
        let mut used = 0;
        for character in text.chars() {
            used += cells(character.encode_utf8(&mut [0; 4]));
            // The last cell is for the ellipsis
            if used >= width {
                break;
            }
            fitted.push(character);
        }
        if width > 0 {
            fitted.push('…');
        }
    }
    let missing = width.saturating_sub(cells(&fitted));
    fitted + &" ".repeat(missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_fitted_by_terminal_cells() {
        for (text, width, expected) in [
            ("abc", 5, "abc  "),
            ("abcde", 5, "abcde"),
            ("abcdef", 5, "abcd…"),
            ("日本語", 6, "日本語"),
            ("日本語", 5, "日本…"),
            // Half a character cannot be shown
            ("日本語", 4, "日… "),
            ("abc", 1, "…"),
            ("abc", 0, ""),
        ] {
            assert_eq!(fit(text, width), expected, "{text} in {width}");
        }
    }
}
