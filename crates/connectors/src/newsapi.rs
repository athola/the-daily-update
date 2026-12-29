//! Top headlines from NewsAPI

use api::news::NewsClient;
use data::models::Story;
use futures::future::{BoxFuture, FutureExt};
use serde::Deserialize;

use crate::options::{read, settings};
use crate::{Connector, ConnectorError, Context};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    #[serde(default = "us")]
    country: String,
}

fn us() -> String {
    "us".to_string()
}

struct NewsApi {
    client: NewsClient,
    country: String,
    limit: usize,
}

pub(crate) fn build(
    options: toml::Table,
    context: &Context,
) -> Result<Box<dyn Connector>, ConnectorError> {
    let Options { country } = read(options)?;
    let key = context.keys.news.clone();
    let key = key.ok_or_else(|| settings("NEWS_API_KEY is missing or invalid"))?;
    Ok(Box::new(NewsApi {
        client: NewsClient::new(key)?,
        country,
        limit: context.limit,
    }))
}

impl Connector for NewsApi {
    fn fetch(&self) -> BoxFuture<'_, Result<Vec<Story>, ConnectorError>> {
        async {
            let news = self
                .client
                .fetch_top_headlines(&self.country, self.limit)
                .await
                .map_err(|e| {
                    ConnectorError::Failed(if e.is_unauthorized() {
                        format!("Check NEWS_API_KEY. {e}")
                    } else {
                        e.to_string()
                    })
                })?;
            if news.is_empty() {
                return Err(ConnectorError::Content("No headlines returned".to_string()));
            }
            Ok(news)
        }
        .boxed()
    }
}
