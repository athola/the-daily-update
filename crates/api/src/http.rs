//! HTTP plumbing shared by all providers

use std::error::Error as _;
use std::io;
use std::iter::successors;
use std::net::IpAddr;
use std::time::Duration;

use data::models::clean_text;
pub use reqwest::Client;
use reqwest::{redirect, ClientBuilder, RequestBuilder, StatusCode, Url};
use serde::de::DeserializeOwned;
use thiserror::Error;

const USER_AGENT: &str = concat!(
    "TheDailyUpdate/",
    env!("CARGO_PKG_VERSION"),
    " (https://github.com/athola/the-daily-update)"
);

/// Largest reply read from a web address or a program. The MCP library has its own limit.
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

    /// With what to check, as the user may have written the address
    #[error("{0}")]
    Connect(&'static str),

    #[error("HTTP request failed: {0}")]
    Request(#[source] reqwest::Error),

    /// The message is empty if the source gave none or it cannot be shown
    #[error("HTTP {status}{}", after_colon(.message))]
    Status { status: StatusCode, message: String },

    #[error("Response is too large")]
    TooLarge,

    /// The decoder can quote a whole response
    #[error("Unexpected response: {}", shorten(&.0.to_string()))]
    Decode(#[from] serde_json::Error),
}

impl From<reqwest::Error> for HttpError {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_connect() {
            Self::Connect(connection_problem(&error))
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

/// Say what to check when a connection failed. The causes are only logged, as they are
/// written for programmers. They do not hold the address.
fn connection_problem(error: &reqwest::Error) -> &'static str {
    let causes: Vec<_> = successors(error.source(), |cause| (*cause).source()).collect();
    let text = causes.iter().map(ToString::to_string);
    let text = text.collect::<Vec<_>>().join(": ");
    log::warn!("Connection failed: {text}");

    let refused = causes
        .iter()
        .filter_map(|cause| cause.downcast_ref::<io::Error>())
        .any(|cause| cause.kind() == io::ErrorKind::ConnectionRefused);
    let mentions = |words: &[&str]| words.iter().any(|word| text.contains(word));
    if refused {
        "Nothing answers at this address. Is the server running?"
    } else if mentions(&["dns error"]) {
        "Server not found. Check its address and your network"
    } else if mentions(&["certificate", "Certificate"]) {
        "The server's certificate was not accepted"
    } else if mentions(&["SSL", "ssl", "TLS", "tls", "handshake"]) {
        "No secure connection. Does the server use https?"
    } else {
        "Could not connect. Check your network"
    }
}

/// HTTP client for the built-in providers. Creating one takes a while, so they share it.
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
/// to another server
fn same_host_redirects() -> redirect::Policy {
    redirect::Policy::custom(|attempt| {
        let original = attempt.previous().first();
        let stays = original.is_some_and(|original| is_same_server(original, attempt.url()));
        if stays && attempt.previous().len() <= MAX_REDIRECTS {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

/// Another port can belong to another program. Moving from http to https is safe.
fn is_same_server(from: &Url, to: &Url) -> bool {
    let place = |url: &Url| (url.scheme() == "https", url.port_or_known_default());
    from.host_str() == to.host_str()
        && (place(from) == place(to)
            || (place(from), place(to)) == ((false, Some(80)), (true, Some(443))))
}

/// Send a request to a built-in provider and decode its JSON body
pub async fn fetch_json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, HttpError> {
    let (status, body) = receive(request).await?;
    if !status.is_success() {
        let message = redirect_message(status).unwrap_or_else(|| error_message(&body));
        return Err(HttpError::Status { status, message });
    }
    Ok(serde_json::from_slice(&body)?)
}

/// Send a request to an address the user chose and return its body. An error page often
/// repeats the address, which can hold a token, so nothing of it is shown.
pub async fn fetch_bytes(request: RequestBuilder) -> Result<Vec<u8>, HttpError> {
    let (status, body) = receive(request).await?;
    if !status.is_success() {
        let message = redirect_message(status).unwrap_or_default();
        return Err(HttpError::Status { status, message });
    }
    Ok(body)
}

async fn receive(request: RequestBuilder) -> Result<(StatusCode, Vec<u8>), HttpError> {
    let mut response = request.send().await?;
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > MAX_BODY_BYTES {
            return Err(HttpError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok((response.status(), body))
}

fn redirect_message(status: StatusCode) -> Option<String> {
    let message = "the address has moved, and the new one was not followed";
    status.is_redirection().then(|| message.to_string())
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
    match field {
        Some(message) => shorten(message),
        None => shorten(&String::from_utf8_lossy(body)),
    }
}

fn shorten(text: &str) -> String {
    clean_text(text).chars().take(MAX_ERROR_CHARS).collect()
}

fn after_colon(message: &str) -> String {
    if message.is_empty() {
        String::new()
    } else {
        format!(": {message}")
    }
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
    async fn an_error_page_of_an_address_the_user_chose_is_not_shown() {
        let page = "The requested URL /feed/SECRET?token=SECRET was not found";
        for body in [page.to_string(), format!(r#"{{"message": "{page}"}}"#)] {
            let url = serve("404 Not Found", "", &body);
            let error = fetch_bytes(test_client().get(url)).await.unwrap_err();
            assert_eq!(error.to_string(), "HTTP 404 Not Found");
        }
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

        // The decoder quotes the text it did not expect
        let long = format!("\"{}\"", "x".repeat(5000));
        let error = fetch("200 OK", &long).await.unwrap_err().to_string();
        assert!(error.len() < 250, "{error}");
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
        assert!(matches!(result, Err(HttpError::Connect(_))), "{result:?}");
        assert_eq!(
            result.unwrap_err().to_string(),
            "Nothing answers at this address. Is the server running?"
        );

        // The test server does not speak TLS
        let url = serve("200 OK", "", "").replace("http", "https");
        let error = fetch_bytes(test_client().get(url)).await.unwrap_err();
        assert!(matches!(error, HttpError::Connect(_)), "{error:?}");
        assert!(!error.to_string().contains("your network"), "{error}");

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
    async fn an_https_address_is_never_left_for_plain_http() {
        for private in [true, false] {
            let client = client_for(&"https://feed.example/".parse().unwrap(), private);
            let request = client.unwrap().get("http://127.0.0.1:1/");
            assert!(request.send().await.unwrap_err().is_builder());
        }
    }

    #[tokio::test]
    async fn redirects_to_another_host_are_not_followed() {
        let target = serve("200 OK", "", "[]");
        // Same server, different host name
        let target = target.replace("127.0.0.1", "localhost");
        let url = serve("302 Found", &format!("Location: {target}\r\n"), "");
        let result: Result<Vec<i32>, _> = fetch_json(test_client().get(url)).await;
        assert_eq!(
            result.unwrap_err().to_string(),
            "HTTP 302 Found: the address has moved, and the new one was not followed"
        );
    }

    #[test]
    fn another_port_is_another_server() {
        for (from, to, same) in [
            ("http://nas.local/a", "http://nas.local/b", true),
            ("https://nas.local/", "https://nas.local:443/", true),
            ("http://nas.local/", "https://nas.local/", true),
            ("https://nas.local/", "http://nas.local/", false),
            ("http://nas.local:8080/", "http://nas.local:9090/", false),
            ("http://nas.local:8080/", "https://nas.local/", false),
            ("https://nas.local/", "https://other.local/", false),
        ] {
            let (from, to) = (from.parse().unwrap(), to.parse().unwrap());
            assert_eq!(is_same_server(&from, &to), same, "{from} to {to}");
        }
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
