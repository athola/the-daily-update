//! A GitHub user's projects, through the REST API:
//! <https://docs.github.com/en/rest/repos/repos#list-repositories-for-a-user>

use data::models::{clean_text, Project};
use reqwest::{Client, StatusCode};
use serde::Deserialize;
use thiserror::Error;

use crate::http::{fetch_json, HttpError};

const API: &str = "https://api.github.com";

/// Older projects are seldom current ones
const MAX_PROJECTS: usize = 10;

#[derive(Debug, Error)]
pub enum GithubError {
    #[error("`user` in [github] is not a GitHub user name")]
    InvalidUser,

    #[error("There is no user {0}. Check `user` in [github]")]
    UnknownUser(String),

    /// GitHub's own message has the reader's network address in it
    #[error("Too many requests from your network. Try again in an hour")]
    RateLimited,

    #[error(transparent)]
    Http(#[from] HttpError),
}

pub struct GithubClient {
    client: Client,
    base_url: String,
    user: String,
}

#[derive(Deserialize)]
struct Repository {
    name: String,
    /// The one with the most code
    language: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
    fork: bool,
    #[serde(default)]
    archived: bool,
}

impl GithubClient {
    pub fn new(client: Client, user: &str) -> Result<Self, GithubError> {
        Self::with(client, API, user)
    }

    /// A client for a test server
    #[cfg(any(test, feature = "test-helpers"))]
    pub fn for_test(base_url: &str, user: &str) -> Result<Self, GithubError> {
        Self::with(crate::test_server::test_client(), base_url, user)
    }

    fn with(client: Client, base_url: &str, user: &str) -> Result<Self, GithubError> {
        // It becomes part of the address
        let valid = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
        if user.is_empty() || !user.chars().all(valid) {
            return Err(GithubError::InvalidUser);
        }
        Ok(Self {
            client,
            base_url: base_url.to_string(),
            user: user.to_string(),
        })
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    /// Get the user's own public projects, most recently changed first
    pub async fn fetch_projects(&self) -> Result<Vec<Project>, GithubError> {
        let request = self
            .client
            .get(format!("{}/users/{}/repos", self.base_url, self.user))
            .query(&[("sort", "pushed"), ("per_page", "100")])
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        let repositories: Vec<Repository> =
            fetch_json(request).await.map_err(|e| self.explain(e))?;
        Ok(repositories
            .into_iter()
            .filter(|repository| !repository.fork && !repository.archived)
            .take(MAX_PROJECTS)
            .map(|repository| Project {
                name: clean_text(&repository.name),
                words: repository
                    .language
                    .iter()
                    .chain(&repository.topics)
                    .map(|word| clean_text(word))
                    .collect(),
            })
            .collect())
    }

    fn explain(&self, error: HttpError) -> GithubError {
        match &error {
            HttpError::Status {
                status: StatusCode::NOT_FOUND,
                ..
            } => GithubError::UnknownUser(self.user.clone()),
            HttpError::Status { status, message }
                if *status == StatusCode::TOO_MANY_REQUESTS || message.contains("rate limit") =>
            {
                GithubError::RateLimited
            }
            _ => GithubError::Http(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_server::{serve, serve_each, test_client};

    #[tokio::test]
    async fn own_active_projects_are_listed_with_their_words() {
        let body = r#"[
            {"name": "the-daily-update", "full_name": "ana/the-daily-update", "private": false,
             "description": null, "language": "Rust", "topics": [], "fork": false,
             "archived": false, "pushed_at": "2026-12-28T00:00:00Z"},
            {"name": "copy", "language": "C", "topics": [], "fork": true, "archived": false},
            {"name": "done", "language": "C", "topics": [], "fork": false, "archived": true},
            {"name": "notes", "language": null, "topics": ["machine-learning"], "fork": false}
        ]"#;
        let (url, requests) = serve_each(&[("200 OK", "", body)]);
        let client = GithubClient::for_test(&url, "ana").unwrap();
        let projects = client.fetch_projects().await.unwrap();
        let project = |name: &str, word: &str| Project {
            name: name.to_string(),
            words: vec![word.to_string()],
        };
        assert_eq!(
            projects,
            [
                project("the-daily-update", "Rust"),
                project("notes", "machine-learning")
            ]
        );

        let request = requests.recv().unwrap().to_lowercase();
        assert!(request.starts_with("get /users/ana/repos?sort=pushed&per_page=100 "));
        // GitHub refuses requests without one
        assert!(request.contains("user-agent: thedailyupdate/"), "{request}");
    }

    #[tokio::test]
    async fn only_the_latest_projects_are_used() {
        let repository = |n| format!(r#"{{"name": "p{n}", "language": null, "fork": false}}"#);
        let body = (0..30).map(repository).collect::<Vec<_>>().join(",");
        let url = serve("200 OK", "", &format!("[{body}]"));
        let client = GithubClient::for_test(&url, "ana").unwrap();
        let projects = client.fetch_projects().await.unwrap();
        assert_eq!((projects.len(), projects[9].name.as_str()), (10, "p9"));
    }

    #[tokio::test]
    async fn failures_say_what_to_do() {
        for (status, message, expected) in [
            ("404 Not Found", "Not Found", "There is no user ana."),
            (
                "403 Forbidden",
                "API rate limit exceeded for 203.0.113.7.",
                "Too many requests from your network.",
            ),
            ("429 Too Many Requests", "", "Too many requests"),
            ("500 Internal Server Error", "Oops", "HTTP 500"),
        ] {
            let url = serve(status, "", &format!(r#"{{"message": "{message}"}}"#));
            let client = GithubClient::for_test(&url, "ana").unwrap();
            let error = client.fetch_projects().await.unwrap_err().to_string();
            assert!(error.starts_with(expected), "{error}");
            assert!(!error.contains("203.0.113.7"), "{error}");
        }
    }

    #[test]
    fn a_user_name_cannot_change_the_address() {
        for user in ["", "../orgs", "a/b", "a?b", "a b", "ü"] {
            let client = GithubClient::new(test_client(), user);
            assert!(matches!(client, Err(GithubError::InvalidUser)), "{user}");
        }
        assert!(GithubClient::new(test_client(), "Ana-1").is_ok());
    }
}
