//! Floating weather widget

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

use super::layout::{format_or_na, render_panel};
use super::relative_time::format_relative_time;
use app::App;
use data::models::WeatherData;

pub(crate) fn render_weather_widget(frame: &mut Frame, app: &App, parent_area: Rect) {
    if app.weather_expanded {
        render_expanded_weather(frame, app, parent_area);
    } else {
        render_collapsed_weather(frame, app, parent_area);
    }
}

fn render_collapsed_weather(frame: &mut Frame, app: &App, parent_area: Rect) {
    let content = match &app.weather {
        Some(weather) => {
            let temp = format_or_na(weather.temperature, |t| format!("{:.0}°F", t));
            let icon = get_weather_icon(weather.condition.as_deref());
            let mut spans = Vec::new();

            // The alert comes first so a narrow terminal cannot cut it off
            if weather.alert_title.is_some() {
                spans.push(Span::styled("⚠ ", Color::Yellow));
            } else if weather.alerts_unavailable {
                spans.push(Span::styled("alerts? ", Color::Yellow));
            }
            spans.extend([
                Span::raw(icon),
                Span::raw(" "),
                Span::styled(&weather.location, Color::White),
                Span::raw(" "),
                Span::styled(temp, Color::Cyan),
            ]);
            Line::from(spans)
        }
        None => Line::styled("Weather unavailable", Color::DarkGray),
    };

    let mut title = vec![Span::styled("[w]", Color::DarkGray)];
    if app.errors.weather.is_some() {
        title.push(Span::styled(" error ", Color::Yellow));
    }

    // Position in bottom-left, as wide as the content needs
    let width = (content.width() as u16).saturating_add(2).max(22);
    let height = 3;
    let area = Rect::new(
        parent_area.x + 2,
        parent_area.y + parent_area.height.saturating_sub(height + 1),
        width.min(parent_area.width.saturating_sub(4)),
        height,
    )
    .intersection(parent_area);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Color::DarkGray)
        .title(Line::from(title));

    // Clear the area behind the widget
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(content).block(block), area);
}

fn render_expanded_weather(frame: &mut Frame, app: &App, parent_area: Rect) {
    let mut lines = match &app.weather {
        Some(weather) => weather_lines(weather),
        None => vec![Line::styled(
            "Weather unavailable. Press 'r' to refresh.",
            Color::DarkGray,
        )],
    };
    // The selected story comes before the alert text, which is the part to lose if the
    // terminal is too short
    if let Some((location, weather)) = app.selected_story_weather() {
        let position = lines.len().min(3);
        lines.insert(position, story_line(location, weather));
    }

    // At the bottom of the parent area, with room for a wrapped error
    let error_room = if app.errors.weather.is_some() { 2 } else { 0 };
    let height = (lines.len() as u16 + 2 + error_room).max(8);
    let y = parent_area.y + parent_area.height.saturating_sub(height);
    let area = Rect::new(parent_area.x, y, parent_area.width, height).intersection(parent_area);
    frame.render_widget(Clear, area);

    let title = vec![Span::styled(" WEATHER ", Color::Cyan)];
    let content = render_panel(frame, area, title, app.errors.weather.as_slice(), true);
    frame.render_widget(Paragraph::new(lines), content);
}

fn weather_lines(weather: &WeatherData) -> Vec<Line<'_>> {
    let condition = weather.condition.as_deref().unwrap_or("Unknown");
    let mut lines = vec![
        Line::from(vec![
            Span::raw(get_weather_icon(Some(condition))),
            Span::raw(" "),
            Span::styled(
                &weather.location,
                Style::default()
                    .fg(Color::White)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" - "),
            Span::raw(condition),
        ]),
        Line::from(vec![
            Span::raw("Temperature: "),
            Span::styled(
                format_or_na(weather.temperature, |t| format!("{:.0}°F", t)),
                Color::Cyan,
            ),
            Span::raw("  │  Humidity: "),
            Span::styled(
                format_or_na(weather.humidity, |h| format!("{}%", h)),
                Color::Blue,
            ),
            Span::raw("  │  Wind: "),
            Span::styled(
                format_or_na(weather.wind_speed, |w| format!("{:.1} mph", w)),
                Color::Green,
            ),
        ]),
        Line::styled(
            format!("Updated: {}", format_relative_time(weather.fetched_at)),
            Color::DarkGray,
        ),
    ];
    lines.extend(alert_lines(weather));
    lines
}

fn alert_lines(weather: &WeatherData) -> Vec<Line<'_>> {
    let warning = Color::Yellow;
    let Some(title) = &weather.alert_title else {
        return if weather.alerts_unavailable {
            vec![
                Line::default(),
                Line::styled(
                    "Alerts unavailable: the National Weather Service check failed",
                    warning,
                ),
            ]
        } else {
            Vec::new()
        };
    };

    let severity = match weather.alert_severity.as_deref() {
        None | Some("Unknown") => String::new(),
        Some(severity) => format!(" ({severity})"),
    };
    let mut lines = vec![
        Line::default(),
        Line::styled(
            format!("⚠ ALERT{severity}: {title}"),
            Style::from(warning).add_modifier(Modifier::BOLD),
        ),
    ];
    if let Some(description) = &weather.alert_description {
        // Truncate long descriptions
        let start: String = description.chars().take(80).collect();
        lines.push(Line::styled(start, warning));
    }
    lines
}

/// The weather where the selected story takes place
fn story_line<'a>(location: &'a str, weather: Option<&'a Result<WeatherData, String>>) -> Line<'a> {
    let mut spans = vec![
        Span::styled("Story: ", Color::Magenta),
        Span::styled(location, Color::White),
        Span::raw(" "),
    ];
    let quiet = Color::DarkGray;
    match weather {
        None => spans.push(Span::styled("loading...", quiet)),
        Some(Err(e)) => spans.push(Span::styled(format!("unavailable: {e}"), quiet)),
        Some(Ok(weather)) => {
            let temp = format_or_na(weather.temperature, |t| format!("{:.0}°F", t));
            spans.push(Span::styled(temp, Color::Cyan));
            if let Some(condition) = &weather.condition {
                spans.push(Span::raw(format!(", {condition}")));
            }
            let warning = Color::Yellow;
            if let Some(alert) = &weather.alert_title {
                spans.push(Span::styled(format!("  ⚠ {alert}"), warning));
            } else if weather.alerts_unavailable {
                spans.push(Span::styled("  alerts?", warning));
            }
        }
    }
    Line::from(spans)
}

/// Get weather icon based on condition
fn get_weather_icon(condition: Option<&str>) -> &'static str {
    match condition.map(|s| s.to_lowercase()).as_deref() {
        Some(c) if c.contains("clear") || c.contains("sun") => "☀",
        Some(c) if c.contains("cloud") => "☁",
        Some(c) if c.contains("rain") || c.contains("drizzle") => "🌧",
        Some(c) if c.contains("thunder") || c.contains("storm") => "⛈",
        Some(c) if c.contains("snow") => "❄",
        Some(c) if c.contains("fog") || c.contains("mist") => "🌫",
        _ => "🌡",
    }
}
