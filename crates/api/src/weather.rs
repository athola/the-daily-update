//! OpenWeatherMap client for fetching weather data

use chrono::Utc;
use data::models::WeatherData;
use reqwest::Client;
use serde::Deserialize;
use thiserror::Error;

use crate::ApiKey;

const WEATHER_API_BASE_URL: &str = "https://api.openweathermap.org/data/2.5";

#[derive(Debug, Error)]
pub enum WeatherApiError {
    #[error("HTTP request failed: {0}")]
    RequestFailed(#[source] reqwest::Error),

    #[error("API error: {0}")]
    ApiError(String),
}

impl From<reqwest::Error> for WeatherApiError {
    /// Drops the URL: OpenWeatherMap takes the API key as a query parameter,
    /// and these errors are shown in the UI.
    fn from(error: reqwest::Error) -> Self {
        Self::RequestFailed(error.without_url())
    }
}

/// Response from OpenWeatherMap /data/2.5/weather endpoint
#[derive(Debug, Deserialize)]
struct WeatherApiResponse {
    main: WeatherMain,
    weather: Vec<WeatherCondition>,
    wind: Option<WeatherWind>,
    name: String,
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
}

/// Normalize location string for OpenWeatherMap API
///
/// OpenWeatherMap rejects US state abbreviations in location strings.
/// This function converts "City, STATE" to "City,US" format.
fn normalize_location(location: &str) -> String {
    // List of US state abbreviations
    const US_STATES: &[&str] = &[
        "AL", "AK", "AZ", "AR", "CA", "CO", "CT", "DE", "FL", "GA", "HI", "ID", "IL", "IN", "IA",
        "KS", "KY", "LA", "ME", "MD", "MA", "MI", "MN", "MS", "MO", "MT", "NE", "NV", "NH", "NJ",
        "NM", "NY", "NC", "ND", "OH", "OK", "OR", "PA", "RI", "SC", "SD", "TN", "TX", "UT", "VT",
        "VA", "WA", "WV", "WI", "WY", "DC",
    ];

    // Check if location contains a comma
    // Use rfind to handle city names with commas (e.g., "Washington, D.C., DC")
    if let Some(comma_pos) = location.rfind(',') {
        let (city_part, state_part) = location.split_at(comma_pos);

        // Guard against empty state part after comma
        if state_part.len() <= 1 {
            return location.to_string();
        }

        let state_trimmed = state_part[1..].trim().to_uppercase();

        // Check if it's a US state abbreviation
        if US_STATES.contains(&state_trimmed.as_str()) {
            return format!("{},US", city_part.trim());
        }
    }

    // Return original location if no transformation needed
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

/// OpenWeatherMap geocoding response (for lat/lon lookup)
#[derive(Debug, Deserialize)]
struct GeocodingResponse {
    lat: f64,
    lon: f64,
}

const NWS_API_BASE: &str = "https://api.weather.gov";
const OWM_GEO_BASE: &str = "https://api.openweathermap.org/geo/1.0";

impl WeatherClient {
    /// Create a new OpenWeatherMap client with the provided API key
    pub fn new(api_key: ApiKey) -> Result<Self, reqwest::Error> {
        Ok(Self {
            api_key,
            client: crate::http_client()?,
        })
    }

    /// Geocode a location string to lat/lon using OpenWeatherMap geocoding API
    async fn geocode(&self, location: &str) -> Result<Option<(f64, f64)>, WeatherApiError> {
        let url = format!("{}/direct", OWM_GEO_BASE);

        let response = self
            .client
            .get(&url)
            .query(&[
                ("q", location),
                ("limit", "1"),
                ("appid", self.api_key.as_str()),
            ])
            .send()
            .await?;

        if !response.status().is_success() {
            return Ok(None);
        }

        let results: Vec<GeocodingResponse> = response.json().await?;

        Ok(results.first().map(|r| (r.lat, r.lon)))
    }

    /// Fetch weather alerts from NWS API using lat/lon coordinates
    async fn fetch_nws_alerts(&self, lat: f64, lon: f64) -> Option<(String, String, String)> {
        let url = format!("{}/alerts/active?point={:.4},{:.4}", NWS_API_BASE, lat, lon);

        let response = self
            .client
            .get(&url)
            .header("Accept", "application/geo+json")
            .send()
            .await
            .ok()?;

        if !response.status().is_success() {
            return None;
        }

        let alerts: NwsAlertsResponse = response.json().await.ok()?;

        // Use the first alert in the order NWS returns them
        alerts.features.into_iter().next().map(|f| {
            let props = f.properties;
            let title = props
                .event
                .or(props.headline)
                .unwrap_or_else(|| "Weather Alert".to_string());
            let description = props.description.unwrap_or_default();
            let severity = props.severity.unwrap_or_else(|| "Unknown".to_string());
            (title, description, severity)
        })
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
    /// Fetch current weather data for a location
    ///
    /// Fetches weather from OpenWeatherMap and alerts from NWS (for US locations).
    async fn fetch_weather(&self, location: &str) -> Result<WeatherData, WeatherApiError> {
        let url = format!("{}/weather", WEATHER_API_BASE_URL);

        // Normalize location to handle US state abbreviations
        let normalized_location = normalize_location(location);

        let response = self
            .client
            .get(&url)
            .query(&[
                ("q", normalized_location.as_str()),
                ("units", "imperial"),
                ("appid", self.api_key.as_str()),
            ])
            .send()
            .await?;

        // Check if the response is successful
        if !response.status().is_success() {
            let status = response.status();
            let error_text = response
                .text()
                .await
                .unwrap_or_else(|e| format!("<body unreadable: {}>", e));
            return Err(WeatherApiError::ApiError(format!(
                "HTTP {}: {}",
                status, error_text
            )));
        }

        let api_response: WeatherApiResponse = response.json().await?;

        // Try to fetch alerts from NWS using geocoding
        let alert = match self.geocode(&normalized_location).await {
            Ok(Some((lat, lon))) => self.fetch_nws_alerts(lat, lon).await,
            _ => None,
        };
        let (alert_title, alert_description, alert_severity) = match alert {
            Some((title, desc, severity)) => (Some(title), Some(desc), Some(severity)),
            None => (None, None, None),
        };

        // Convert API response to WeatherData
        let weather_data = WeatherData {
            location: api_response.name,
            temperature: Some(api_response.main.temp),
            condition: api_response.weather.first().map(|w| w.main.clone()),
            humidity: Some(api_response.main.humidity),
            wind_speed: api_response.wind.map(|w| w.speed),
            alert_title,
            alert_description,
            alert_severity,
            fetched_at: Utc::now(),
        };

        Ok(weather_data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn us_state_suffix_becomes_country_code() {
        for (input, expected) in [
            ("Austin, TX", "Austin,US"),
            ("New York, NY", "New York,US"),
            ("Washington, DC", "Washington,US"),
            ("Boston, ma", "Boston,US"),
            ("Portland,OR", "Portland,US"),
            ("Chicago,  IL  ", "Chicago,US"),
            ("Washington, D.C., DC", "Washington, D.C.,US"),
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
            assert_eq!(normalize_location(&format!("City, {code}")), "City,US");
        }
    }

    #[test]
    fn other_locations_are_unchanged() {
        for location in [
            "",
            ",",
            "City,",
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

    #[tokio::test]
    async fn request_errors_do_not_expose_the_api_key() {
        // Nothing listens on port 1, so this is refused or times out locally
        let error = Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_millis(100))
            .build()
            .unwrap()
            .get("http://127.0.0.1:1/weather")
            .query(&[("appid", "SECRET")])
            .send()
            .await
            .unwrap_err();
        assert!(error.to_string().contains("SECRET"));

        let error = WeatherApiError::from(error);
        assert!(!error.to_string().contains("SECRET"), "{error}");
        assert!(!format!("{error:?}").contains("SECRET"), "{error:?}");
    }

    #[test]
    fn test_weather_api_response_deserialization() {
        let json = r#"{
            "main": {
                "temp": 72.5,
                "humidity": 65
            },
            "weather": [
                {
                    "main": "Clear"
                }
            ],
            "wind": {
                "speed": 10.5
            },
            "name": "New York"
        }"#;

        let response: WeatherApiResponse = serde_json::from_str(json).expect("Should deserialize");
        assert_eq!(response.main.temp, 72.5);
        assert_eq!(response.main.humidity, 65);
        assert_eq!(response.weather[0].main, "Clear");
        assert_eq!(response.wind.unwrap().speed, 10.5);
        assert_eq!(response.name, "New York");
    }

    #[test]
    fn test_weather_api_response_without_wind() {
        let json = r#"{
            "main": {
                "temp": 72.5,
                "humidity": 65
            },
            "weather": [
                {
                    "main": "Clear"
                }
            ],
            "name": "New York"
        }"#;

        let response: WeatherApiResponse =
            serde_json::from_str(json).expect("Should deserialize without wind");
        assert!(response.wind.is_none());
    }

    #[test]
    fn test_nws_alerts_response_deserialization() {
        let json = r#"{
            "features": [
                {
                    "properties": {
                        "event": "Winter Storm Warning",
                        "headline": "Winter Storm Warning issued",
                        "description": "Heavy snow expected",
                        "severity": "Severe"
                    }
                }
            ]
        }"#;

        let response: NwsAlertsResponse =
            serde_json::from_str(json).expect("Should deserialize NWS alerts");
        assert_eq!(response.features.len(), 1);
        assert_eq!(
            response.features[0].properties.event,
            Some("Winter Storm Warning".to_string())
        );
        assert_eq!(
            response.features[0].properties.severity,
            Some("Severe".to_string())
        );
    }

    #[test]
    fn test_nws_alerts_empty_response() {
        let json = r#"{"features": []}"#;

        let response: NwsAlertsResponse =
            serde_json::from_str(json).expect("Should deserialize empty NWS alerts");
        assert!(response.features.is_empty());
    }

    #[test]
    fn test_nws_alerts_with_null_fields() {
        let json = r#"{
            "features": [
                {
                    "properties": {
                        "event": null,
                        "headline": "Some headline",
                        "description": null,
                        "severity": null
                    }
                }
            ]
        }"#;

        let response: NwsAlertsResponse =
            serde_json::from_str(json).expect("Should deserialize NWS alerts with nulls");
        assert!(response.features[0].properties.event.is_none());
        assert_eq!(
            response.features[0].properties.headline,
            Some("Some headline".to_string())
        );
    }

    #[test]
    fn test_geocoding_response_deserialization() {
        let json = r#"[{"lat": 40.7128, "lon": -74.0060}]"#;

        let results: Vec<GeocodingResponse> =
            serde_json::from_str(json).expect("Should deserialize geocoding response");
        assert_eq!(results.len(), 1);
        assert!((results[0].lat - 40.7128).abs() < 0.001);
        assert!((results[0].lon - (-74.0060)).abs() < 0.001);
    }
}
