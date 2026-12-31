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
use super::relative_time::short_age;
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
    let width = content
        .width
        .saturating_sub(Span::raw(SELECTION).width() as u16);
    let columns = Columns::new(app, width);
    if let Some(selected) = app.news.get(app.news_selected) {
        if describe_selected && content.height >= MIN_HEIGHT_FOR_REASONS {
            let [list, reasons] =
                Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(content);
            // The end can be cut off, so what is nowhere else comes first
            let (_, rest) = split(&selected.item.headline, columns.headline);
            let rest = match rest {
                "" => String::new(),
                rest => format!("…{rest}"),
            };
            let mut parts = vec![rest, selected.reasons(), details(selected)];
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

/// What stands after the headline, in this order
#[derive(Clone, Copy, PartialEq)]
enum Detail {
    Why,
    Source,
    Score,
    Comments,
    Age,
}

/// Widths of the parts of a row.
///
/// The parts line up, so that stories can be compared by looking down a column. A headline
/// that is too long is shortened, and what stands after it stays in sight.
struct Columns {
    headline: usize,
    details: Vec<(Detail, usize)>,
}

const MARKER: usize = 2;
/// The eye loses the row when the details are too far from the headline
const MAX_HEADLINE: usize = 90;
const MAX_WHY: usize = 56;

impl Columns {
    fn new(app: &App, width: u16) -> Self {
        let has = |value: fn(&Ranked) -> bool| app.news.iter().any(value);
        // Each from the width at which it leaves enough for the headline
        let mut details: Vec<(Detail, usize)> = [
            (155, Detail::Why, 36),
            (95, Detail::Source, 16),
            (55, Detail::Score, 9),
            (115, Detail::Comments, 10),
            (25, Detail::Age, 5),
        ]
        .into_iter()
        .filter(|(least, detail, _)| {
            let is_known = match detail {
                Detail::Score => has(|ranked| ranked.item.score.is_some()),
                Detail::Comments => has(|ranked| ranked.item.comments.is_some()),
                Detail::Why | Detail::Source | Detail::Age => true,
            };
            width >= *least && is_known
        })
        .map(|(_, detail, width)| (detail, width))
        .collect();

        let taken: usize = details.iter().map(|(_, width)| width + GAP.len()).sum();
        let mut headline = (width as usize).saturating_sub(MARKER + taken);
        if let Some((Detail::Why, why)) = details.first_mut() {
            let spare = headline.saturating_sub(MAX_HEADLINE);
            headline -= spare;
            *why = MAX_WHY.min(*why + spare);
        }
        Self { headline, details }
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

        let count = |count: Option<u32>, unit| {
            count.map_or_else(String::new, |count| format!("{count} {unit}"))
        };
        for &(detail, width) in &self.details {
            let text = match detail {
                Detail::Why => fit(&ranked.reasons(), width),
                Detail::Source => fit(item.publisher(), width),
                Detail::Score => fit_right(&count(item.score, "pts"), width),
                Detail::Comments => fit_right(&count(item.comments, "cmts"), width),
                Detail::Age => {
                    // The day it was first seen is not its date
                    let about = if item.dated { "" } else { "~" };
                    fit_right(&format!("{about}{}", short_age(item.published_at)), width)
                }
            };
            let colour = match detail {
                Detail::Why => Color::Cyan,
                _ => Color::DarkGray,
            };
            spans.push(Span::styled(format!("{GAP}{text}"), colour));
        }
        Line::from(spans)
    }
}

fn cells(text: &str) -> usize {
    Span::raw(text).width()
}

/// Split a text that is wider than this many terminal cells, with one left for an ellipsis.
/// Some characters take two, and some that follow each other are drawn as one.
fn split(text: &str, width: usize) -> (&str, &str) {
    if cells(text) <= width {
        return (text, "");
    }
    let (mut used, mut end) = (0, 0);
    for part in Span::raw(text).styled_graphemes(Style::default()) {
        used += cells(part.symbol);
        if used >= width {
            break;
        }
        end += part.symbol.len();
    }
    text.split_at(end)
}

fn shortened(text: &str, width: usize) -> (String, String) {
    let (start, rest) = split(text, width);
    let ellipsis = if rest.is_empty() || width == 0 {
        ""
    } else {
        "…"
    };
    let fitted = format!("{start}{ellipsis}");
    let missing = " ".repeat(width.saturating_sub(cells(&fitted)));
    (fitted, missing)
}

/// Fill or shorten to this many terminal cells
fn fit(text: &str, width: usize) -> String {
    let (text, missing) = shortened(text, width);
    text + &missing
}

/// The same with the text at the right
fn fit_right(text: &str, width: usize) -> String {
    let (text, missing) = shortened(text, width);
    missing + &text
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
            // A flag and a family are several characters each
            ("🇩🇪🇫🇷🇮🇹", 5, "🇩🇪🇫🇷…"),
            ("👩‍👩‍👧 abc", 4, "👩‍👩‍👧 …"),
            ("abc", 1, "…"),
            ("abc", 0, ""),
        ] {
            assert_eq!(fit(text, width), expected, "{text} in {width}");
        }
        assert_eq!(fit_right("9 pts", 7), "  9 pts");
        assert_eq!(fit_right("123456 pts", 7), "123456…");
    }
}
