//! Help overlay modal

use ratatui::{
    layout::{Constraint, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

use app::App;

pub(crate) fn render_help_overlay(frame: &mut Frame, app: &App, area: Rect) {
    let (nav_keys, date_keys) = if app.config.general.vim_mode {
        ("j / k", "h / l")
    } else {
        ("↑ / ↓", "← / →")
    };

    let sections = [
        (
            "Navigation",
            vec![
                (nav_keys, "Select headline"),
                (date_keys, "Navigate dates (past 7 days)"),
                ("d", "Jump to today"),
                ("Tab", "Switch panels"),
            ],
        ),
        (
            "News",
            vec![
                ("m", "For you, rising, latest, projects"),
                ("c", "One source, or all"),
                ("[ / ]", "More interests / popularity"),
                ("↑  ◇", "Rising / off your interests"),
            ],
        ),
        (
            "Actions",
            vec![
                ("r", "Refresh all data"),
                ("w", "Open or close the weather"),
                ("s", "Open stock browser"),
                ("?", "Show this help"),
                ("q", "Quit application"),
            ],
        ),
    ];

    let mut lines = Vec::new();
    for (title, keybinds) in sections {
        if !lines.is_empty() {
            lines.push(Line::default());
        }
        lines.push(Line::styled(title, Modifier::BOLD));
        for (key, desc) in keybinds {
            lines.push(Line::from(vec![
                Span::styled(format!("{key:10}"), Color::Cyan),
                Span::raw(desc),
            ]));
        }
    }

    // On the border, so that it stays when a low terminal cuts off the end of the list
    let block = Block::default()
        .title(Span::styled(
            " Help - The Daily Update ",
            Style::from(Color::Cyan).add_modifier(Modifier::BOLD),
        ))
        .title_bottom(Line::styled(" Press any key to close ", Color::DarkGray))
        .borders(Borders::ALL)
        .border_style(Color::Cyan);
    let height = Constraint::Length(lines.len() as u16 + 2);
    // Most of a phone's width, because every line has to fit
    let needed = lines.iter().map(Line::width).max().unwrap_or(0) as u16 + 2;
    let width = Constraint::Length(needed.max(area.width / 5 * 3));
    let modal_area = area.centered(width, height);
    let inner = block.inner(modal_area);
    frame.render_widget(Clear, modal_area);
    frame.render_widget(block, modal_area);
    frame.render_widget(Paragraph::new(lines), inner);
}
