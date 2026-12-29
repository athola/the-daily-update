//! Help overlay modal

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

use app::App;

use super::layout::centered_rect;

/// Render the help overlay
pub fn render_help_overlay(frame: &mut Frame, app: &App, area: Rect) {
    // Calculate modal area (60% width, almost the full height)
    let modal_area = centered_rect(60, 96, area);

    // Clear the background
    frame.render_widget(Clear, modal_area);

    // Main modal block
    let block = Block::default()
        .title(Span::styled(
            " Help - The Daily Update ",
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));

    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);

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
                ("w", "Toggle weather panel"),
                ("s", "Open stock browser"),
                ("?", "Show this help"),
                ("q", "Quit application"),
            ],
        ),
    ];

    let mut lines = Vec::new();
    for (title, keybinds) in sections {
        lines.push(Line::styled(
            title,
            Style::default().add_modifier(Modifier::BOLD),
        ));
        for (key, desc) in keybinds {
            lines.push(Line::from(vec![
                Span::styled(format!("{:12}", key), Style::default().fg(Color::Cyan)),
                Span::raw(desc),
            ]));
        }
        lines.push(Line::default());
    }
    lines.push(Line::styled(
        "Press any key to close",
        Style::default().fg(Color::DarkGray),
    ));

    frame.render_widget(Paragraph::new(lines), inner);
}
