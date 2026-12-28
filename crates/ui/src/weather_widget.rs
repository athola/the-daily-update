//! Floating weather widget

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
    Frame,
};

use super::layout::panel_block;
use super::relative_time::format_relative_time;
use app::App;
use data::models::WeatherSource;

/// Render the weather widget (floating in bottom-left of parent area)
pub fn render_weather_widget(frame: &mut Frame, app: &App, parent_area: Rect) {
    if app.weather_expanded {
        render_expanded_weather(frame, app, parent_area);
    } else {
        render_collapsed_weather(frame, app, parent_area);
    }
}

/// Render collapsed weather widget (small floating box)
fn render_collapsed_weather(frame: &mut Frame, app: &App, parent_area: Rect) {
    let content = match &app.weather {
        Some(weather) => {
            let temp = format_or_na(weather.temperature, |t| format!("{:.0}°F", t));
            let icon = get_weather_icon(weather.condition.as_deref());
            let mut spans = Vec::new();

            // The alert comes first so a narrow terminal cannot cut it off
            if weather.alert_title.is_some() {
                spans.push(Span::styled("⚠ ", Style::default().fg(Color::Yellow)));
            } else if weather.alerts_unavailable {
                spans.push(Span::styled("alerts? ", Style::default().fg(Color::Yellow)));
            }
            spans.extend([
                Span::raw(icon),
                Span::raw(" "),
                Span::styled(&weather.location, Style::default().fg(Color::White)),
                Span::raw(" "),
                Span::styled(temp, Style::default().fg(Color::Cyan)),
            ]);
            // Context indicator for news-based location
            if app.weather_source == WeatherSource::NewsContext {
                spans.push(Span::styled(" [news]", Style::default().fg(Color::Magenta)));
            }
            Line::from(spans)
        }
        None => Line::styled("Weather unavailable", Style::default().fg(Color::DarkGray)),
    };

    let mut title = vec![Span::styled("[w]", Style::default().fg(Color::DarkGray))];
    if app.errors.weather.is_some() {
        title.push(Span::styled(
            " update failed ",
            Style::default().fg(Color::Yellow),
        ));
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
        .border_style(Style::default().fg(Color::DarkGray))
        .title(Line::from(title));

    // Clear the area behind the widget
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(content).block(block), area);
}

/// Render expanded weather panel (full width)
fn render_expanded_weather(frame: &mut Frame, app: &App, parent_area: Rect) {
    // Full width panel at bottom of parent area
    let height = 8;
    let y = parent_area.y + parent_area.height.saturating_sub(height);
    let area = Rect::new(parent_area.x, y, parent_area.width, height).intersection(parent_area);

    // Clear the area
    frame.render_widget(Clear, area);

    let title = vec![Span::styled(" WEATHER ", Style::default().fg(Color::Cyan))];
    let block = panel_block(title, &app.errors.weather, true);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    match &app.weather {
        Some(weather) => {
            let temp = format_or_na(weather.temperature, |t| format!("{:.0}°F", t));

            let humidity = format_or_na(weather.humidity, |h| format!("{}%", h));

            let wind = format_or_na(weather.wind_speed, |w| format!("{:.1} mph", w));

            let condition = weather.condition.as_deref().unwrap_or("Unknown");
            let icon = get_weather_icon(Some(condition));
            let updated = format_relative_time(weather.fetched_at);

            let context_label = if app.weather_source == WeatherSource::NewsContext {
                " (from news context)"
            } else {
                ""
            };

            let mut lines = vec![
                Line::from(vec![
                    Span::raw(icon),
                    Span::raw(" "),
                    Span::styled(
                        &weather.location,
                        Style::default()
                            .fg(Color::White)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(context_label, Style::default().fg(Color::Magenta)),
                    Span::raw(" - "),
                    Span::raw(condition),
                ]),
                Line::from(vec![
                    Span::raw("Temperature: "),
                    Span::styled(temp, Style::default().fg(Color::Cyan)),
                    Span::raw("  │  Humidity: "),
                    Span::styled(humidity, Style::default().fg(Color::Blue)),
                    Span::raw("  │  Wind: "),
                    Span::styled(wind, Style::default().fg(Color::Green)),
                ]),
                Line::from(vec![Span::styled(
                    format!("Updated: {}", updated),
                    Style::default().fg(Color::DarkGray),
                )]),
            ];

            // Add alert if present
            if let Some(alert_title) = &weather.alert_title {
                lines.push(Line::from(vec![]));
                lines.push(Line::from(vec![Span::styled(
                    format!("⚠ ALERT: {}", alert_title),
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                )]));
                if let Some(desc) = &weather.alert_description {
                    // Truncate long descriptions
                    let desc_short: String = desc.chars().take(80).collect();
                    lines.push(Line::from(vec![Span::styled(
                        desc_short,
                        Style::default().fg(Color::Yellow),
                    )]));
                }
            } else if weather.alerts_unavailable {
                lines.push(Line::default());
                lines.push(Line::styled(
                    "Alerts unavailable: the National Weather Service could not be reached",
                    Style::default().fg(Color::Yellow),
                ));
            }

            let content = Paragraph::new(lines);
            frame.render_widget(content, inner);
        }
        None => {
            let msg = Paragraph::new("Weather unavailable. Press 'r' to refresh.")
                .style(Style::default().fg(Color::DarkGray));
            frame.render_widget(msg, inner);
        }
    }
}

fn format_or_na<T>(value: Option<T>, format: impl FnOnce(T) -> String) -> String {
    value.map_or_else(|| "N/A".to_string(), format)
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
