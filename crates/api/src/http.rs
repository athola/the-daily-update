//! HTTP plumbing shared by all providers

use std::time::Duration;

use data::models::clean_text;
use reqwest::{redirect, Client, ClientBuilder, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use thiserror::Error;

const USER_AGENT: &str = concat!(
    "TheDailyUpdate/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/athola/the-daily-update)"
);

const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
const MAX_ERROR_CHARS: usize = 200;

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
        self.has_status(StatusCode::UNAUTHORIZED) || self.has_status(StatusCode::FORBIDDEN)
    }

    fn has_status(&self, expected: StatusCode) -> bool {
        matches!(self, Self::Status { status, .. } if *status == expected)
    }
}

/// HTTP client shared by all providers
pub(crate) fn http_client() -> Result<Client, HttpError> {
    Ok(client_builder().build()?)
}

fn client_builder() -> ClientBuilder {
    Client::builder()
        .user_agent(USER_AGENT)
        .timeout(Duration::from_secs(30))
        .https_only(true)
        .referer(false)
        .redirect(same_host_redirects())
}

/// API keys travel in custom headers and query strings, which reqwest would pass on
/// to another host
fn same_host_redirects() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        let original = attempt.previous().first().and_then(|url| url.host_str());
        if original != attempt.url().host_str() || attempt.previous().len() > 5 {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

/// Send a request and decode its JSON body
pub(crate) async fn fetch_json<T: DeserializeOwned>(
    request: RequestBuilder,
) -> Result<T, HttpError> {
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
    Ok(serde_json::from_slice(&body)?)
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
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::mpsc;

    /// Serve one canned response on localhost and return the server's base URL
    pub(crate) fn serve(status: &str, headers: &str, body: &str) -> String {
        serve_each(&[(status, headers, body)]).0
    }

    /// Serve canned responses in turn, passing on the requests they answered
    pub(crate) fn serve_each(responses: &[(&str, &str, &str)]) -> (String, mpsc::Receiver<String>) {
        let responses: Vec<String> = responses
            .iter()
            .map(|(status, headers, body)| {
                format!(
                    "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            })
            .collect();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, requests) = mpsc::channel();
        std::thread::spawn(move || {
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                let length = stream.read(&mut request).unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&request[..length]).into_owned());
                let _ = stream.write_all(response.as_bytes());
            }
        });
        (url, requests)
    }

    /// A client that can reach the test servers, which do not use HTTPS
    pub(crate) fn test_client() -> Client {
        client_builder()
            .https_only(false)
            .no_proxy()
            .build()
            .unwrap()
    }

    async fn fetch(status: &str, body: &str) -> Result<Vec<i32>, HttpError> {
        let url = serve(status, "", body);
        fetch_json(test_client().get(url)).await
    }

    #[tokio::test]
    async fn success_is_decoded() {
        assert_eq!(fetch("200 OK", "[1, 2]").await.unwrap(), [1, 2]);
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
        // Take a free port, then stop listening on it
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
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
}
