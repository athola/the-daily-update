//! How fast stories gather points and comments, compared with what is usual at their source

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use data::models::NewsItem;

use crate::hours;

/// Points come in quickly at first and then dry up: after this many hours a story has about
/// two thirds of all it will get. Fitted to finished stories, for which Hacker News gave 9
/// hours and Lobsters 18.
const ATTENTION_HOURS: f64 = 12.0;

/// Every story is treated as if it had spent this long at its source's usual pace before
/// it was posted. A few early votes then say little, as in Hacker News's `age + 2`.
const HEAD_START_HOURS: f64 = 2.0;

/// Shortest time to divide by, so that one vote in the first minute is not sixty an hour
const MIN_AGE_HOURS: f64 = 0.5;

/// With fewer stories there is no telling what is usual at a source
const MIN_STORIES: usize = 5;

/// Points plus half the comments, so that an argument does not count like a good story.
/// None if the source counts neither.
fn engagement(score: Option<u32>, comments: Option<u32>) -> Option<f64> {
    if score.is_none() && comments.is_none() {
        return None;
    }
    let count = |n: Option<u32>| f64::from(n.unwrap_or(0));
    Some(count(score) + count(comments) / 2.0)
}

/// The usual engagement per hour of attention at each connector
pub(crate) struct UsualPace(HashMap<String, f64>);

#[derive(Debug, Clone, Copy)]
pub(crate) struct Popularity {
    /// From 0, through 0.5 for usual or unknown, to 1
    pub level: f64,
    pub pace: Option<f64>,
}

impl UsualPace {
    pub fn of(items: &[NewsItem]) -> Self {
        let mut paces: HashMap<String, Vec<f64>> = HashMap::new();
        for item in items {
            if let Some(engagement) = engagement(item.score, item.comments) {
                let pace = engagement / attention(item, item.fetched_at).max(MIN_AGE_HOURS);
                paces.entry(item.connector.clone()).or_default().push(pace);
            }
        }
        Self(
            paces
                .into_iter()
                .filter(|(_, paces)| paces.len() >= MIN_STORIES)
                .map(|(connector, paces)| (connector, typical(paces)))
                .collect(),
        )
    }

    pub fn popularity(&self, item: &NewsItem) -> Popularity {
        let unknown = Popularity {
            level: 0.5,
            pace: None,
        };
        let usual = self.0.get(&item.connector).copied().unwrap_or(0.0);
        let now = engagement(item.score, item.comments);
        let Some(now) = now.filter(|_| usual > 0.0) else {
            return unknown;
        };
        let attention_now = attention(item, item.fetched_at);
        let overall = (HEAD_START_HOURS * usual + now) / (HEAD_START_HOURS + attention_now);
        // Lately matters more the longer ago an earlier fetch was
        let current = item
            .earlier
            .filter(|_| item.dated)
            .and_then(|earlier| Some((earlier.at, engagement(earlier.score, earlier.comments)?)))
            .map_or(overall, |(at, before)| {
                let gained = (now - before).max(0.0);
                let elapsed = (attention_now - attention(item, at)).max(0.0);
                (HEAD_START_HOURS * overall + gained) / (HEAD_START_HOURS + elapsed)
            });
        let pace = current / usual;
        Popularity {
            level: pace / (pace + 1.0),
            pace: Some(pace),
        }
    }
}

impl Popularity {
    /// The level given a second source. Sites copy links from each other, so the second
    /// one closes only part of the gap.
    pub(crate) fn confirmed_by(&self, other: &Self) -> f64 {
        self.level + (1.0 - self.level) * other.level / 2.0
    }
}

/// The age of a story in hours that count less and less as attention moves on. Dividing by
/// the real age would punish old stories twice, as `freshness` already fades them.
/// A story without a date counts as finished, which compares it by its total.
fn attention(item: &NewsItem, at: DateTime<Utc>) -> f64 {
    if !item.dated {
        return ATTENTION_HOURS;
    }
    let age = hours(at - item.published_at);
    ATTENTION_HOURS * (1.0 - (-age / ATTENTION_HOURS).exp())
}

/// The median, or the mean if most stories have nothing yet
fn typical(mut paces: Vec<f64>) -> f64 {
    paces.sort_by(f64::total_cmp);
    let middle = paces.len() / 2;
    let median = if paces.len().is_multiple_of(2) {
        (paces[middle - 1] + paces[middle]) / 2.0
    } else {
        paces[middle]
    };
    if median > 0.0 {
        median
    } else {
        paces.iter().sum::<f64>() / paces.len() as f64
    }
}
