//! Weather: a panel beside the stocks, one line, or everything

use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};

use super::layout::{format_or_na, render_on_bottom_border, render_panel, wrapped_height, BORDERS};
use super::relative_time::format_relative_time;
use app::App;
use data::models::{Alerts, WeatherData};

/// The weather in one line, for a screen without room for its panel
pub(crate) fn weather_summary(app: &App) -> Line<'_> {
    let mut spans = vec![Span::styled("[w] ", Color::DarkGray)];
    if app.errors.weather.is_some() {
        spans.push(Span::styled("error ", Color::Yellow));
    }
    match &app.weather {
        Some(weather) => {
            spans.extend(place_and_temperature(weather));
            spans.push(Span::raw(" "));
        }
        None => spans.push(Span::styled("Weather unavailable ", Color::DarkGray)),
    }
    Line::from(spans)
}

/// The weather beside the stocks, the most important first
pub(crate) fn render_weather_panel(frame: &mut Frame, app: &App, area: Rect) {
    let title = vec![Span::raw(" WEATHER ")];
    let content = render_panel(frame, area, title, app.errors.weather.as_slice(), false);
    render_on_bottom_border(frame, area, Line::styled("[w] more ", Color::DarkGray));

    let Some(weather) = &app.weather else {
        let text = Line::styled("Weather unavailable", Color::DarkGray);
        frame.render_widget(text, content);
        return;
    };
    let mut lines = vec![Line::from(place_and_temperature(weather))];
    if let Some(alert) = weather.alerts.active() {
        lines.push(Line::styled(format!("⚠ {}", alert.title), Color::Yellow));
    }
    lines.extend([
        Line::raw(weather.condition.as_deref().unwrap_or("Unknown")),
        Line::from(vec![Span::raw("Humidity: "), humidity(weather)]),
        Line::from(vec![Span::raw("Wind: "), wind(weather)]),
        updated(weather),
    ]);
    frame.render_widget(Paragraph::new(lines), content);
}

/// All that is known about the weather, over the full width
pub(crate) fn render_expanded_weather(frame: &mut Frame, app: &App, area: Rect) {
    let title = vec![Span::styled(" WEATHER ", Color::Cyan)];
    let content = render_panel(frame, area, title, app.errors.weather.as_slice(), true);
    let mut lines = expanded_lines(app);
    // The selected story comes before the alert text, which is the part to lose if the
    // terminal is too short
    if let Some((location, weather)) = app.selected_story_weather() {
        let position = lines.len().min(3);
        lines.insert(position, story_line(location, weather));
    }
    if wrapped_height(&lines, content.width) > content.height {
        let more = Line::styled(" … ", Color::Yellow).right_aligned();
        render_on_bottom_border(frame, area, more);
    }
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), content);
}

/// Room for the usual lines and the weather of the selected story, whether or not they are
/// known, so that the panels do not move with a refresh or the selection. Only an alert, or a
/// failed check for one, makes the panel higher. Both are rare and matter.
pub(crate) fn expanded_weather_height(app: &App, width: u16) -> u16 {
    let inside = width.saturating_sub(BORDERS);
    // The place, the update and the story
    let others = 3;
    let numbers = wrapped_height(&[Line::raw(LONGEST_NUMBERS)], inside);
    let alert = app.weather.as_ref().map(alert_lines).unwrap_or_default();
    others + numbers + wrapped_height(&alert, inside) + BORDERS
}

/// As in `weather_lines`
const LONGEST_NUMBERS: &str = "Temperature: 100°F  │  Humidity: 100%  │  Wind: 100.0 mph";

fn expanded_lines(app: &App) -> Vec<Line<'_>> {
    match &app.weather {
        Some(weather) => weather_lines(weather),
        None => vec![Line::styled(
            "Weather unavailable. Press 'r' to refresh.",
            Color::DarkGray,
        )],
    }
}

fn place_and_temperature(weather: &WeatherData) -> Vec<Span<'_>> {
    // The alert comes first so that nothing can cut it off
    let mut spans = match weather.alerts {
        Alerts::Active(_) => vec![Span::styled("⚠ ", Color::Yellow)],
        Alerts::Unknown => vec![Span::styled("alerts? ", Color::Yellow)],
        Alerts::None => Vec::new(),
    };
    spans.extend([
        Span::raw(get_weather_icon(weather.condition.as_deref())),
        Span::raw(" "),
        Span::styled(&weather.location, Color::White),
        Span::raw(" "),
        temperature(weather),
    ]);
    spans
}

fn temperature(weather: &WeatherData) -> Span<'static> {
    let text = format_or_na(weather.temperature, |t| format!("{t:.0}°F"));
    Span::styled(text, Color::Cyan)
}

fn humidity(weather: &WeatherData) -> Span<'static> {
    let text = format_or_na(weather.humidity, |h| format!("{h}%"));
    Span::styled(text, Color::Blue)
}

fn wind(weather: &WeatherData) -> Span<'static> {
    let text = format_or_na(weather.wind_speed, |w| format!("{w:.1} mph"));
    Span::styled(text, Color::Green)
}

fn updated(weather: &WeatherData) -> Line<'static> {
    let age = format_relative_time(weather.fetched_at);
    Line::styled(format!("Updated: {age}"), Color::DarkGray)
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
            temperature(weather),
            Span::raw("  │  Humidity: "),
            humidity(weather),
            Span::raw("  │  Wind: "),
            wind(weather),
        ]),
        updated(weather),
    ];
    lines.extend(alert_lines(weather));
    lines
}

fn alert_lines(weather: &WeatherData) -> Vec<Line<'_>> {
    let warning = Color::Yellow;
    let alert = match &weather.alerts {
        Alerts::None => return Vec::new(),
        Alerts::Unknown => {
            return vec![Line::styled(
                "Alerts unavailable: the National Weather Service check failed",
                warning,
            )]
        }
        Alerts::Active(alert) => alert,
    };
    let severity = match alert.severity.as_str() {
        "" | "Unknown" => String::new(),
        severity => format!(" ({severity})"),
    };
    let mut lines = vec![Line::styled(
        format!("⚠ ALERT{severity}: {}", alert.title),
        Style::from(warning).add_modifier(Modifier::BOLD),
    )];
    if !alert.description.is_empty() {
        lines.push(Line::styled(&alert.description, warning));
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
            spans.push(temperature(weather));
            if let Some(condition) = &weather.condition {
                spans.push(Span::raw(format!(", {condition}")));
            }
            let warning = Color::Yellow;
            match &weather.alerts {
                Alerts::Active(alert) => {
                    spans.push(Span::styled(format!("  ⚠ {}", alert.title), warning));
                }
                Alerts::Unknown => spans.push(Span::styled("  alerts?", warning)),
                Alerts::None => {}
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
