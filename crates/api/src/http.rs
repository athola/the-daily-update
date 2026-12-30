//! HTTP plumbing shared by all providers

use std::net::IpAddr;
use std::time::Duration;

use data::models::clean_text;
use reqwest::{redirect, Client, ClientBuilder, RequestBuilder, StatusCode, Url};
use serde::de::DeserializeOwned;
use thiserror::Error;

const USER_AGENT: &str = concat!(
    "TheDailyUpdate/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/athola/the-daily-update)"
);

/// Largest reply read from any source
pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_CHARS: usize = 200;
const MAX_REDIRECTS: usize = 5;
const TIMEOUT: Duration = Duration::from_secs(30);

/// Why a request failed. Messages are shown in the UI, so they never contain the
/// URL: OpenWeatherMap takes the API key as a query parameter.
#[derive(Debug, Error)]
pub enum HttpError {
    #[error("Timed out waiting for a reply")]
    Timeout,

    #[error("Could not connect. Check your network")]
    Connect,

    #[error("HTTP request failed: {0}")]
    Request(#[source] reqwest::Error),

    #[error("HTTP {status}: {message}")]
    Status { status: StatusCode, message: String },

    #[error("Response is too large")]
    TooLarge,

    #[error("Unexpected response: {0}")]
    Decode(#[from] serde_json::Error),
}

impl From<reqwest::Error> for HttpError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_connect() {
            Self::Connect
        } else {
            Self::Request(error.without_url())
        }
    }
}

impl HttpError {
    /// Whether the provider refused the API key
    pub fn is_unauthorized(&self) -> bool {
        matches!(
            self,
            Self::Status {
                status: StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN,
                ..
            }
        )
    }
}

/// HTTP client for the built-in providers
pub fn http_client() -> Result<Client, HttpError> {
    Ok(client_builder().build()?)
}

pub(crate) fn client_builder() -> ClientBuilder {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(TIMEOUT)
        .https_only(true)
        .referer(false)
        .redirect(same_host_redirects())
}

/// HTTP client for an address the user chose. Plain HTTP works only if the address asks
/// for it, as a server on the local network may. Feeds often move to another host, which
/// is followed unless `private` headers would go along.
pub fn client_for(url: &Url, private: bool) -> Result<Client, HttpError> {
    let plain = url.scheme() == "http";
    let mut builder = client_builder().https_only(!plain);
    if is_this_computer(url) {
        builder = builder.no_proxy();
    }
    let builder = if private {
        builder
    } else {
        builder.redirect(redirect::Policy::limited(MAX_REDIRECTS))
    };
    Ok(builder.build()?)
}

/// A proxy cannot reach a server that runs next to the app
fn is_this_computer(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let address = host.trim_matches(['[', ']']).parse::<IpAddr>();
    host == "localhost" || address.is_ok_and(|address| address.is_loopback())
}

/// API keys travel in custom headers and query strings, which reqwest would pass on
/// to another host
fn same_host_redirects() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        let original = attempt.previous().first().and_then(|url| url.host_str());
        if original != attempt.url().host_str() || attempt.previous().len() > MAX_REDIRECTS {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

/// Send a request and decode its JSON body
pub async fn fetch_json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, HttpError> {
    Ok(serde_json::from_slice(&fetch_bytes(request).await?)?)
}

/// Send a request and return its body
pub async fn fetch_bytes(request: RequestBuilder) -> Result<Vec<u8>, HttpError> {
    let mut response = request.send().await?;
    let status = response.status();

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(HttpError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }

    if !status.is_success() {
        return Err(HttpError::Status {
            status,
            message: error_message(&body),
        });
    }
    Ok(body)
}

/// Extract a short message from an error body: the providers' JSON message field
/// when present, else the start of the text
fn error_message(body: &[u8]) -> String {
    let json: Option<serde_json::Value> = serde_json::from_slice(body).ok();
    let field = json.as_ref().and_then(|json| {
        ["message", "detail"]
            .iter()
            .find_map(|key| json.get(key)?.as_str())
    });
    let text = match field {
        Some(message) => clean_text(message),
        None => clean_text(&String::from_utf8_lossy(body)),
    };
    text.chars().take(MAX_ERROR_CHARS).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{serve, test_client};

    async fn fetch(status: &str, body: &str) -> Result<Vec<i32>, HttpError> {
        let url = serve(status, "", body);
        fetch_json(test_client().get(url)).await
    }

    #[tokio::test]
    async fn error_bodies_are_reduced_to_a_short_clean_message() {
        let error = fetch(
            "401 Unauthorized",
            r#"{"cod":401,"message":"Bad\u001b[2J key"}"#,
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "HTTP 401 Unauthorized: Bad [2J key");
        assert!(error.is_unauthorized());

        let page = format!("<html>{}", "x".repeat(5000));
        let error = fetch("502 Bad Gateway", &page).await.unwrap_err();
        assert!(error.to_string().len() < 250);
        assert!(!error.is_unauthorized());
    }

    #[tokio::test]
    async fn oversized_and_malformed_bodies_are_errors() {
        let big = " ".repeat(MAX_BODY_BYTES + 1);
        assert!(matches!(
            fetch("200 OK", &big).await,
            Err(HttpError::TooLarge)
        ));
        assert!(matches!(
            fetch("200 OK", "<html>").await,
            Err(HttpError::Decode(_))
        ));
    }

    #[tokio::test]
    async fn request_errors_do_not_expose_the_api_key() {
        // Refused by the HTTPS rule, so nothing is sent
        let request = http_client()
            .unwrap()
            .get("http://127.0.0.1:1/?appid=SECRET");
        let error = request.send().await.unwrap_err();
        assert!(error.to_string().contains("SECRET"));

        let error = HttpError::from(error);
        assert!(!error.to_string().contains("SECRET"), "{error}");
        assert!(!format!("{error:?}").contains("SECRET"), "{error:?}");
    }

    #[tokio::test]
    async fn connection_failures_are_told_apart() {
        // Held but not listening, so that no server of another test can get the port
        let closed = tokio::net::TcpSocket::new_v4().unwrap();
        closed.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let url = format!("http://{}", closed.local_addr().unwrap());
        let result: Result<(), _> = fetch_json(test_client().get(url)).await;
        assert!(matches!(result, Err(HttpError::Connect)), "{result:?}");

        // Connections are accepted by the system but never answered
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", silent.local_addr().unwrap());
        let request = test_client().get(url).timeout(Duration::from_millis(100));
        let result: Result<(), _> = fetch_json(request).await;
        assert!(matches!(result, Err(HttpError::Timeout)), "{result:?}");
    }

    #[tokio::test]
    async fn plain_http_is_refused() {
        let request = http_client().unwrap().get("http://127.0.0.1:1/");
        // Refused before connecting, unlike a request to a closed port
        assert!(request.send().await.unwrap_err().is_builder());
    }

    #[tokio::test]
    async fn redirects_to_another_host_are_not_followed() {
        let target = serve("200 OK", "", "[]");
        // Same server, different host name
        let target = target.replace("127.0.0.1", "localhost");
        let url = serve("302 Found", &format!("Location: {target}\r\n"), "");
        let result: Result<Vec<i32>, _> = fetch_json(test_client().get(url)).await;
        assert!(matches!(result, Err(HttpError::Status { .. })));
    }

    #[tokio::test]
    async fn private_headers_stay_with_the_host_the_user_chose() {
        for private in [true, false] {
            let target = serve("200 OK", "", "[1]").replace("127.0.0.1", "localhost");
            let url = serve("302 Found", &format!("Location: {target}\r\n"), "");
            let client = client_for(&url.parse().unwrap(), private).unwrap();
            let result: Result<Vec<i32>, _> = fetch_json(client.get(url)).await;
            assert_eq!(result.is_err(), private, "{result:?}");
        }
    }

    #[test]
    fn only_this_computer_is_asked_without_a_proxy() {
        for (url, local) in [
            ("http://localhost:3000/mcp", true),
            ("http://127.0.0.2/", true),
            ("http://[::1]:80/", true),
            ("http://192.168.1.5/", false),
            ("https://localhost.example/", false),
        ] {
            assert_eq!(is_this_computer(&url.parse().unwrap()), local, "{url}");
        }
    }
}
