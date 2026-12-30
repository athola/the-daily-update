//! Any web address that answers with RSS, Atom, JSON Feed or other JSON

use std::collections::BTreeMap;

use api::http::{client_for, fetch_bytes};
use futures::future::{BoxFuture, FutureExt};
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT};
use reqwest::{Client, Url};
use serde::Deserialize;

use crate::parse::{stories, Fields, Mapping};
use crate::{options, Connector, ConnectorError, Context, Fetched};

const ACCEPTED: &str = "application/rss+xml, application/atom+xml, application/feed+json, \
                        application/json;q=0.9, application/xml;q=0.8, */*;q=0.5";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    url: String,
    #[serde(default)]
    headers: BTreeMap<String, String>,
    items: Option<String>,
    #[serde(default)]
    fields: Fields,
}

struct Feed {
    client: Client,
    url: Url,
    headers: HeaderMap,
    mapping: Mapping,
    limit: usize,
}

pub(crate) fn build(
    options: toml::Table,
    context: &Context,
) -> Result<Box<dyn Connector>, ConnectorError> {
    let options: Options = options::read(options)?;
    let url = options::web_address(&options.url)?;
    let mut headers = options::headers(&options.headers)?;
    let client = client_for(&url, !headers.is_empty())?;
    headers
        .entry(ACCEPT)
        .or_insert(HeaderValue::from_static(ACCEPTED));
    Ok(Box::new(Feed {
        client,
        mapping: Mapping {
            items: options.items,
            fields: options.fields,
            address: Some(url.to_string()),
        },
        url,
        headers,
        limit: context.limit,
    }))
}

impl Connector for Feed {
    fn fetch(&self) -> BoxFuture<'_, Result<Fetched, ConnectorError>> {
        async {
            let request = self.client.get(self.url.clone());
            let body = fetch_bytes(request.headers(self.headers.clone())).await?;
            stories(&body, &self.mapping, self.limit)
        }
        .boxed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::test_server::{serve_each, test_client};

    #[tokio::test]
    async fn headers_are_sent_and_the_answer_is_read() {
        let (url, requests) = serve_each(&[("200 OK", "", r#"[{"title": "Story"}]"#)]);
        let headers = BTreeMap::from([("X-Token".to_string(), "abc".to_string())]);
        let feed = Feed {
            client: test_client(),
            url: Url::parse(&url).unwrap(),
            headers: options::headers(&headers).unwrap(),
            mapping: Mapping::default(),
            limit: 5,
        };
        assert_eq!(feed.fetch().await.unwrap().stories[0].headline, "Story");
        let request = requests.recv().unwrap().to_lowercase();
        assert!(request.contains("x-token: abc"), "{request}");
    }
}
