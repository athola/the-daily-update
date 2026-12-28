//! OpenWeatherMap client for current weather, with alerts from the US National
//! Weather Service (NWS)

use std::time::Duration;

use chrono::Utc;
use data::models::{clean_text, WeatherData};
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;
use thiserror::Error;

use crate::http::{fetch_json, http_client, HttpError};
use crate::ApiKey;

const WEATHER_API_BASE_URL: &str = "https://api.openweathermap.org/data/2.5";
const NWS_API_BASE: &str = "https://api.weather.gov";

/// The weather is ready before alerts are checked, so alerts get less time
const ALERT_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Error)]
pub enum WeatherApiError {
    #[error(transparent)]
    Http(#[from] HttpError),
}

/// Response from OpenWeatherMap /data/2.5/weather endpoint
#[derive(Debug, Deserialize)]
struct WeatherApiResponse {
    main: WeatherMain,
    weather: Vec<WeatherCondition>,
    wind: Option<WeatherWind>,
    name: String,
    coord: Option<Coordinates>,
    sys: Option<WeatherSys>,
}

#[derive(Debug, Deserialize)]
struct Coordinates {
    lat: f64,
    lon: f64,
}

#[derive(Debug, Deserialize)]
struct WeatherSys {
    country: Option<String>,
}

/// Main weather metrics from API response
#[derive(Debug, Deserialize)]
struct WeatherMain {
    temp: f64,
    humidity: i32,
}

/// Weather condition from API response
#[derive(Debug, Deserialize)]
struct WeatherCondition {
    main: String,
}

/// Wind data from API response
#[derive(Debug, Deserialize)]
struct WeatherWind {
    speed: f64,
}

/// Client for interacting with OpenWeatherMap API
pub struct WeatherClient {
    api_key: ApiKey,
    client: Client,
    weather_url: String,
    alerts_url: String,
}

/// Normalize location string for OpenWeatherMap API
///
/// A US state is only recognized when followed by the country, so "City, ST" and
/// "City ST" become "City,ST,US".
fn normalize_location(location: &str) -> String {
    const US_STATES: &[&str] = &[
        "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA",
        "KS", "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ",
        "NM", "NY", "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT",
        "VA", "WA", "WV", "WI", "WY", "DC",
    ];

    let location = location.trim();
    if let Some((city, state)) = location.rsplit_once([',', ' ']) {
        let city = city.trim_end_matches([',', ' ']);
        let state = state.to_uppercase();
        if !city.is_empty() && US_STATES.contains(&state.as_str()) {
            return format!("{},{},US", city, state);
        }
    }

    location.to_string()
}

/// NWS alerts API response
#[derive(Debug, Deserialize)]
struct NwsAlertsResponse {
    features: Vec<NwsAlertFeature>,
}

/// NWS alert feature
#[derive(Debug, Deserialize)]
struct NwsAlertFeature {
    properties: NwsAlertProperties,
}

/// NWS alert properties
#[derive(Debug, Deserialize)]
struct NwsAlertProperties {
    event: Option<String>,
    headline: Option<String>,
    description: Option<String>,
    severity: Option<String>,
}

/// The parts of an NWS alert the UI shows
#[derive(Debug, PartialEq)]
struct Alert {
    title: String,
    description: String,
    severity: String,
}

/// Pick the most severe alert; NWS does not sort them
fn most_severe(alerts: NwsAlertsResponse) -> Option<Alert> {
    const SEVERITIES: &[&str] = &["Extreme", "Severe", "Moderate", "Minor"];

    alerts
        .features
        .into_iter()
        .map(|feature| feature.properties)
        .min_by_key(|alert| {
            SEVERITIES
                .iter()
                .position(|s| alert.severity.as_deref() == Some(s))
                .unwrap_or(SEVERITIES.len())
        })
        .map(|alert| Alert {
            title: clean_text(
                &alert
                    .event
                    .or(alert.headline)
                    .unwrap_or_else(|| "Weather Alert".to_string()),
            ),
            description: clean_text(&alert.description.unwrap_or_default()),
            severity: clean_text(&alert.severity.unwrap_or_else(|| "Unknown".to_string())),
        })
}

impl WeatherClient {
    /// Create a new OpenWeatherMap client with the provided API key
    pub fn new(api_key: ApiKey) -> Result<Self, HttpError> {
        Ok(Self {
            api_key,
            client: http_client()?,
            weather_url: WEATHER_API_BASE_URL.to_string(),
            alerts_url: NWS_API_BASE.to_string(),
        })
    }

    fn weather_request(&self, location: &str) -> RequestBuilder {
        self.client
            .get(format!("{}/weather", self.weather_url))
            .query(&[
                ("q", normalize_location(location).as_str()),
                ("units", "imperial"),
                ("appid", self.api_key.as_str()),
            ])
    }

    fn alerts_request(&self, point: &Coordinates) -> RequestBuilder {
        self.client
            .get(format!(
                "{}/alerts/active?point={:.4},{:.4}",
                self.alerts_url, point.lat, point.lon
            ))
            .header("Accept", "application/geo+json")
            .timeout(ALERT_TIMEOUT)
    }

    /// Get the most severe active alert. NWS covers only the US and its territories,
    /// so elsewhere there is nothing to check.
    async fn fetch_alert(&self, weather: &WeatherApiResponse) -> Result<Option<Alert>, HttpError> {
        let country = weather.sys.as_ref().and_then(|sys| sys.country.as_deref());
        let covered =
            country.is_none_or(|country| ["US", "PR", "GU", "VI", "AS", "MP"].contains(&country));
        match &weather.coord {
            Some(point) if covered => {
                Ok(most_severe(fetch_json(self.alerts_request(point)).await?))
            }
            _ => Ok(None),
        }
    }
}

impl std::str::FromStr for WeatherClient {
    type Err = Box<dyn std::error::Error + Send + Sync>;

    fn from_str(api_key: &str) -> Result<Self, Self::Err> {
        let key: ApiKey = api_key.parse()?;
        Ok(Self::new(key)?)
    }
}

impl crate::WeatherProvider for WeatherClient {
    async fn fetch_weather(&self, location: &str) -> Result<WeatherData, WeatherApiError> {
        let weather: WeatherApiResponse = fetch_json(self.weather_request(location)).await?;
        let alert = self.fetch_alert(&weather).await;
        Ok(to_weather_data(weather, alert))
    }
}

/// Combine the weather with the outcome of the alert check
fn to_weather_data(
    weather: WeatherApiResponse,
    alert: Result<Option<Alert>, HttpError>,
) -> WeatherData {
    let alerts_unavailable = alert.is_err();
    let (alert_title, alert_description, alert_severity) = match alert.ok().flatten() {
        Some(alert) => (
            Some(alert.title),
            Some(alert.description),
            Some(alert.severity),
        ),
        None => (None, None, None),
    };

    WeatherData {
        location: clean_text(&weather.name),
        temperature: Some(weather.main.temp),
        condition: weather.weather.first().map(|w| clean_text(&w.main)),
        humidity: Some(weather.main.humidity),
        wind_speed: weather.wind.map(|w| w.speed),
        alert_title,
        alert_description,
        alert_severity,
        alerts_unavailable,
        fetched_at: Utc::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::serve;
    use crate::WeatherProvider;

    #[test]
    fn us_states_are_sent_with_the_country() {
        for (input, expected) in [
            ("Austin, TX", "Austin,TX,US"),
            ("Portland,OR", "Portland,OR,US"),
            ("Portland, ME", "Portland,ME,US"),
            ("Boston, ma", "Boston,MA,US"),
            ("austin tx", "austin,TX,US"),
            ("  Chicago,  IL  ", "Chicago,IL,US"),
            ("Washington, D.C., DC", "Washington, D.C.,DC,US"),
        ] {
            assert_eq!(normalize_location(input), expected);
        }
    }

    #[test]
    fn every_state_and_dc_is_recognized() {
        let codes =
            "AL AK AZ AR CA CO CT DE FL GA HI ID IL IN IA KS KY LA ME MD MA MI MN MS MO MT \
                     NE NV NH NJ NM NY NC ND OH OK OR PA RI SC SD TN TX UT VT VA WA WV WI WY DC";
        assert_eq!(codes.split_whitespace().count(), 51);
        for code in codes.split_whitespace() {
            let expected = format!("City,{code},US");
            assert_eq!(normalize_location(&format!("City, {code}")), expected);
        }
    }

    #[test]
    fn other_locations_are_unchanged() {
        for location in [
            "",
            ",",
            "City,",
            ", TX",
            "TX",
            "Santa Fe",
            "London",
            "London,UK",
            "Paris, France",
            "Boston,US",
            "City, AB",
            "City, Province, Canada",
        ] {
            assert_eq!(normalize_location(location), location);
        }
    }

    #[test]
    fn requests_use_the_expected_urls() {
        let client: WeatherClient = "KEY".parse().unwrap();
        let weather = client.weather_request("Austin, TX").build().unwrap();
        assert_eq!(
            weather.url().as_str(),
            "https://api.openweathermap.org/data/2.5/weather?q=Austin%2CTX%2CUS&units=imperial&appid=KEY"
        );

        let point = Coordinates {
            lat: 30.26715,
            lon: -97.74306,
        };
        let alerts = client.alerts_request(&point).build().unwrap();
        assert_eq!(
            alerts.url().as_str(),
            "https://api.weather.gov/alerts/active?point=30.2672,-97.7431"
        );
    }

    fn weather_response(extra: &str) -> WeatherApiResponse {
        serde_json::from_str(&format!(
            r#"{{"main": {{"temp": 72.5, "humidity": 65}}, "weather": [{{"main": "Clear"}}],
                 "name": "New York"{extra}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn weather_is_converted() {
        let data = to_weather_data(
            weather_response(r#", "wind": {"speed": 10.5}"#),
            Ok(Some(Alert {
                title: "Flood Warning".to_string(),
                description: "Water".to_string(),
                severity: "Severe".to_string(),
            })),
        );
        assert_eq!(data.location, "New York");
        assert_eq!(data.temperature, Some(72.5));
        assert_eq!(data.condition.as_deref(), Some("Clear"));
        assert_eq!(data.humidity, Some(65));
        assert_eq!(data.wind_speed, Some(10.5));
        assert_eq!(data.alert_title.as_deref(), Some("Flood Warning"));
        assert!(!data.alerts_unavailable);
    }

    #[test]
    fn failed_alert_check_differs_from_no_alert() {
        let none = to_weather_data(weather_response(""), Ok(None));
        assert!(none.alert_title.is_none() && !none.alerts_unavailable);

        let failed = to_weather_data(weather_response(""), Err(HttpError::TooLarge));
        assert!(failed.alert_title.is_none() && failed.alerts_unavailable);
        assert_eq!(failed.temperature, Some(72.5));
    }

    /// Fetch weather from local servers that stand in for both providers
    async fn fetch_from_servers(sys: &str, alerts_status: &str, alerts: &str) -> WeatherData {
        let weather = format!(
            r#"{{"main": {{"temp": 72.5, "humidity": 65}}, "weather": [{{"main": "Clear"}}],
                 "name": "Austin", "coord": {{"lat": 30.3, "lon": -97.7}}{sys}}}"#
        );
        let client = WeatherClient {
            api_key: "KEY".parse().unwrap(),
            client: Client::builder().no_proxy().build().unwrap(),
            weather_url: serve("200 OK", "", &weather),
            alerts_url: serve(alerts_status, "", alerts),
        };
        client.fetch_weather("Austin, TX").await.unwrap()
    }

    #[tokio::test]
    async fn us_weather_includes_active_alerts() {
        let alerts = r#"{"features": [{"properties": {"event": "Flood Warning"}}]}"#;
        // Without a country the place may be in the US, so alerts are still checked
        for sys in [r#", "sys": {"country": "US"}"#, r#", "sys": {}"#, ""] {
            let data = fetch_from_servers(sys, "200 OK", alerts).await;
            assert_eq!(data.alert_title.as_deref(), Some("Flood Warning"), "{sys}");
            assert!(!data.alerts_unavailable);
        }
    }

    #[tokio::test]
    async fn weather_survives_a_failed_alert_check() {
        let sys = r#", "sys": {"country": "US"}"#;
        let data = fetch_from_servers(sys, "500 Internal Server Error", "").await;
        assert_eq!(data.temperature, Some(72.5));
        assert!(data.alerts_unavailable);
    }

    #[tokio::test]
    async fn alerts_are_not_checked_outside_the_us() {
        let client: WeatherClient = "KEY".parse().unwrap();
        let london =
            weather_response(r#", "coord": {"lat": 51.5, "lon": -0.1}, "sys": {"country": "GB"}"#);
        assert_eq!(client.fetch_alert(&london).await.unwrap(), None);
    }

    fn alert_from(features: &str) -> Option<Alert> {
        most_severe(serde_json::from_str(&format!(r#"{{"features": [{features}]}}"#)).unwrap())
    }

    #[test]
    fn the_most_severe_alert_wins() {
        let alert = alert_from(
            r#"{"properties": {"event": "Heat Advisory", "severity": "Minor"}},
               {"properties": {"event": "Unrated"}},
               {"properties": {"event": "Tornado Warning", "severity": "Extreme"}},
               {"properties": {"event": "Flood Warning", "severity": "Severe"}}"#,
        );
        assert_eq!(alert.unwrap().title, "Tornado Warning");
        assert_eq!(alert_from(""), None);
    }

    #[test]
    fn missing_alert_fields_have_fallbacks() {
        let alert = alert_from(
            r#"{"properties": {"event": null, "headline": "Some headline",
                               "description": "Snow\nexpected", "severity": null}}"#,
        );
        assert_eq!(
            alert.unwrap(),
            Alert {
                title: "Some headline".to_string(),
                description: "Snow expected".to_string(),
                severity: "Unknown".to_string(),
            }
        );
    }
}
