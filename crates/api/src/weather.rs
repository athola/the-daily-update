//! OpenWeatherMap client for current weather, with alerts from the US National
//! Weather Service (NWS)

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use config::ApiKey;
use data::models::{clean_text, WeatherData};
use jiff::Timestamp;
use reqwest::{Client, RequestBuilder};
use serde::Deserialize;

use crate::http::{fetch_json, http_client, HttpError};

const WEATHER_API_BASE_URL: &str = "https://api.openweathermap.org/data/2.5";
const GEOCODING_API_BASE_URL: &str = "https://api.openweathermap.org/geo/1.0";
const NWS_API_BASE: &str = "https://api.weather.gov";

/// The weather is ready before alerts are checked, so alerts get less time
const ALERT_TIMEOUT: Duration = Duration::from_secs(8);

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

#[derive(Debug, Clone, Deserialize)]
struct Coordinates {
    lat: f64,
    lon: f64,
}

/// A match from OpenWeatherMap's /geo/1.0/direct endpoint
#[derive(Debug, Clone, Deserialize)]
struct Place {
    name: String,
    #[serde(flatten)]
    point: Coordinates,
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
    geocoding_url: String,
    alerts_url: String,
    /// Places found so far, by the text that was looked up. They do not move.
    places: Mutex<HashMap<String, Place>>,
}

/// Normalize location string for OpenWeatherMap's Geocoding API
///
/// A US state is only recognized when followed by the country, so "City, ST" and
/// "City ST" become "City,ST,US". Many state codes are also country codes, so when that
/// place is not found, `find_place` tries the original text.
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
        // In "Toronto, ON, CA" the last code can only be a country
        let has_region = city.rsplit_once(',').is_some_and(|(_, region)| {
            let region = region.trim();
            region.len() == 2 && region.chars().all(|c| c.is_ascii_alphabetic())
        });
        if !city.is_empty() && !has_region && US_STATES.contains(&state.as_str()) {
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

/// The parts of an NWS alert that are shown
#[derive(Debug, PartialEq)]
struct Alert {
    title: String,
    description: String,
    severity: String,
}

#[derive(Debug, PartialEq)]
enum AlertCheck {
    NoAlert,
    Active(Alert),
    Failed,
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
            geocoding_url: GEOCODING_API_BASE_URL.to_string(),
            alerts_url: NWS_API_BASE.to_string(),
            places: Mutex::default(),
        })
    }

    /// `place` is either coordinates or a name
    fn weather_request(&self, place: &[(&str, String)]) -> RequestBuilder {
        self.client
            .get(format!("{}/weather", self.weather_url))
            .query(place)
            .query(&[("units", "imperial"), ("appid", self.api_key.as_str())])
    }

    /// `query` is a place in one of OpenWeatherMap's formats, such as "City,ST,US"
    fn geocoding_request(&self, query: &str) -> RequestBuilder {
        self.client
            .get(format!("{}/direct", self.geocoding_url))
            .query(&[
                ("q", query),
                ("limit", "1"),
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

    /// Look up a place, once per session if it is found
    async fn find_place(&self, location: &str) -> Result<Option<Place>, HttpError> {
        let known = self.places().get(location).cloned();
        if known.is_some() {
            return Ok(known);
        }

        let normalized = normalize_location(location);
        let mut found: Vec<Place> = fetch_json(self.geocoding_request(&normalized)).await?;
        if found.is_empty() && normalized != location {
            found = fetch_json(self.geocoding_request(location)).await?;
        }
        let place = found.into_iter().next();
        if let Some(place) = &place {
            self.places().insert(location.to_string(), place.clone());
        }
        Ok(place)
    }

    fn places(&self) -> MutexGuard<'_, HashMap<String, Place>> {
        self.places.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn current_weather(&self, location: &str) -> Result<WeatherApiResponse, HttpError> {
        let location = location.trim();
        let Some(place) = self.find_place(location).await? else {
            // The older lookup by name is deprecated, but may know names that the
            // Geocoding API does not, such as ones with the country written out
            return fetch_json(self.weather_request(&[("q", location.to_string())])).await;
        };
        let point = [
            ("lat", place.point.lat.to_string()),
            ("lon", place.point.lon.to_string()),
        ];
        let weather: WeatherApiResponse = fetch_json(self.weather_request(&point)).await?;
        Ok(WeatherApiResponse {
            // For coordinates the response may name a district or province instead
            name: place.name,
            ..weather
        })
    }

    /// Check for the most severe active alert. NWS covers only the US and its
    /// territories, so elsewhere there is nothing to check.
    async fn check_alerts(&self, weather: &WeatherApiResponse) -> AlertCheck {
        let country = weather.sys.as_ref().and_then(|sys| sys.country.as_deref());
        let covered =
            country.is_none_or(|country| ["US", "PR", "GU", "VI", "AS", "MP"].contains(&country));
        if !covered {
            return AlertCheck::NoAlert;
        }
        let Some(point) = &weather.coord else {
            return AlertCheck::Failed;
        };
        match fetch_json(self.alerts_request(point)).await {
            Ok(alerts) => most_severe(alerts).map_or(AlertCheck::NoAlert, AlertCheck::Active),
            Err(e) => {
                log::warn!("Weather alert check: {e}");
                AlertCheck::Failed
            }
        }
    }
}

impl crate::WeatherProvider for WeatherClient {
    async fn fetch_weather(&self, location: &str) -> Result<WeatherData, HttpError> {
        let weather = self.current_weather(location).await?;
        let alerts = self.check_alerts(&weather).await;
        Ok(to_weather_data(weather, alerts))
    }
}

/// Combine the weather with the outcome of the alert check
fn to_weather_data(weather: WeatherApiResponse, alerts: AlertCheck) -> WeatherData {
    let alerts_unavailable = alerts == AlertCheck::Failed;
    let (alert_title, alert_description, alert_severity) = match alerts {
        AlertCheck::Active(alert) => (
            Some(alert.title),
            Some(alert.description),
            Some(alert.severity),
        ),
        AlertCheck::NoAlert | AlertCheck::Failed => (None, None, None),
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
        fetched_at: Timestamp::now(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{serve, serve_each, test_client};
    use crate::WeatherProvider;

    fn client() -> WeatherClient {
        WeatherClient::new(ApiKey::parse("KEY").unwrap()).unwrap()
    }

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
            "Toronto, ON, CA",
            "Austin,TX,US",
        ] {
            assert_eq!(normalize_location(location), location);
        }
    }

    #[test]
    fn requests_use_the_expected_urls() {
        let client = client();
        let place = client.geocoding_request("Austin,TX,US").build().unwrap();
        assert_eq!(
            place.url().as_str(),
            "https://api.openweathermap.org/geo/1.0/direct?q=Austin%2CTX%2CUS&limit=1&appid=KEY"
        );
        let point = [("lat", "30.3".to_string()), ("lon", "-97.7".to_string())];
        let weather = client.weather_request(&point).build().unwrap();
        assert_eq!(
            weather.url().as_str(),
            "https://api.openweathermap.org/data/2.5/weather?lat=30.3&lon=-97.7&units=imperial&appid=KEY"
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
            AlertCheck::Active(Alert {
                title: "Flood Warning".to_string(),
                description: "Water".to_string(),
                severity: "Severe".to_string(),
            }),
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
        let none = to_weather_data(weather_response(""), AlertCheck::NoAlert);
        assert!(none.alert_title.is_none() && !none.alerts_unavailable);

        let failed = to_weather_data(weather_response(""), AlertCheck::Failed);
        assert!(failed.alert_title.is_none() && failed.alerts_unavailable);
        assert_eq!(failed.temperature, Some(72.5));
    }

    const AUSTIN: &str = r#"[{"name": "Austin", "local_names": {"en": "Austin"},
                             "lat": 30.3, "lon": -97.7, "country": "US", "state": "Texas"}]"#;

    /// Fetch weather from local servers that stand in for the providers
    async fn fetch_from_servers(sys: &str, alerts_status: &str, alerts: &str) -> WeatherData {
        let weather = format!(
            r#"{{"main": {{"temp": 72.5, "humidity": 65}}, "weather": [{{"main": "Clear"}}],
                 "name": "Austin", "coord": {{"lat": 30.3, "lon": -97.7}}{sys}}}"#
        );
        let client = WeatherClient {
            client: test_client(),
            geocoding_url: serve("200 OK", "", AUSTIN),
            weather_url: serve("200 OK", "", &weather),
            alerts_url: serve(alerts_status, "", alerts),
            ..client()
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
        let london =
            weather_response(r#", "coord": {"lat": 51.5, "lon": -0.1}, "sys": {"country": "GB"}"#);
        assert_eq!(client().check_alerts(&london).await, AlertCheck::NoAlert);
    }

    #[tokio::test]
    async fn a_us_place_without_coordinates_cannot_be_checked() {
        let weather = weather_response(r#", "sys": {"country": "US"}"#);
        assert_eq!(client().check_alerts(&weather).await, AlertCheck::Failed);
    }

    const REPORT: &str = r#"{"main": {"temp": 1.0, "humidity": 1}, "weather": [],
                             "name": "Some District", "sys": {"country": "CA"}}"#;

    /// Fetch weather twice for one location. Returns the results' names and the requests
    /// that each server got.
    async fn fetch_twice(
        location: &str,
        places: &[(&str, &str, &str)],
    ) -> (Vec<String>, Vec<String>, Vec<String>) {
        let (geocoding_url, lookups) = serve_each(places);
        let (weather_url, reports) = serve_each(&[("200 OK", "", REPORT), ("200 OK", "", REPORT)]);
        let client = WeatherClient {
            client: test_client(),
            geocoding_url,
            weather_url,
            ..client()
        };
        let mut names = Vec::new();
        for _ in 0..2 {
            names.push(client.fetch_weather(location).await.unwrap().location);
        }
        let lines = |requests: std::sync::mpsc::Receiver<String>| {
            let first_line = |r: String| r.lines().next().unwrap().to_string();
            requests.try_iter().map(first_line).collect()
        };
        (names, lines(lookups), lines(reports))
    }

    #[tokio::test]
    async fn a_place_is_looked_up_once_and_keeps_its_name() {
        let (names, lookups, reports) =
            fetch_twice(" Austin, TX ", &[("200 OK", "", AUSTIN)]).await;
        assert_eq!(names, ["Austin", "Austin"]);
        assert_eq!(lookups.len(), 1);
        assert!(lookups[0].contains("q=Austin%2CTX%2CUS&"), "{lookups:?}");
        assert_eq!(reports.len(), 2);
        assert!(reports.iter().all(|r| r.contains("lat=30.3&lon=-97.7&")));
    }

    #[tokio::test]
    async fn a_country_code_that_looks_like_a_state_is_tried_as_typed() {
        let toronto = r#"[{"name": "Toronto", "lat": 43.7, "lon": -79.4, "country": "CA"}]"#;
        let (names, lookups, _) = fetch_twice(
            "Toronto, CA",
            &[("200 OK", "", "[]"), ("200 OK", "", toronto)],
        )
        .await;
        assert_eq!(names, ["Toronto", "Toronto"]);
        assert!(lookups[0].contains("q=Toronto%2CCA%2CUS&"), "{lookups:?}");
        assert!(lookups[1].contains("q=Toronto%2C+CA&"), "{lookups:?}");
    }

    #[tokio::test]
    async fn a_place_the_geocoder_does_not_know_is_looked_up_by_name() {
        let none = ("200 OK", "", "[]");
        let (names, lookups, reports) = fetch_twice("Toronto, Canada", &[none, none]).await;
        assert_eq!(names, ["Some District", "Some District"]);
        assert_eq!(
            lookups.len(),
            2,
            "only places that were found are remembered"
        );
        assert!(reports[0].contains("q=Toronto%2C+Canada&"), "{reports:?}");
    }

    #[tokio::test]
    async fn a_failed_lookup_is_an_error_and_not_tried_again() {
        let (geocoding_url, requests) =
            serve_each(&[("401 Unauthorized", "", ""), ("200 OK", "", AUSTIN)]);
        let client = WeatherClient {
            client: test_client(),
            geocoding_url,
            ..client()
        };
        let error = client.fetch_weather("Austin, TX").await.unwrap_err();
        assert!(error.is_unauthorized());
        assert_eq!(requests.try_iter().count(), 1);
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
