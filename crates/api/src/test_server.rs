//! Canned HTTP servers on localhost, so tests need no network

use std::io::{Read, Write};
use std::sync::mpsc;

use reqwest::Client;

use crate::http::client_builder;

/// Serve one canned response on localhost and return the server's base URL
pub fn serve(status: &str, headers: &str, body: &str) -> String {
    serve_each(&[(status, headers, body)]).0
}

/// Serve canned responses in turn, passing on the requests they answered
pub fn serve_each(responses: &[(&str, &str, &str)]) -> (String, mpsc::Receiver<String>) {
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
pub fn test_client() -> Client {
    client_builder()
        .https_only(false)
        .no_proxy()
        .build()
        .unwrap()
}
