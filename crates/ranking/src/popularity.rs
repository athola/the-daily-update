//! How fast stories gather points and comments, compared with what is usual at their source

use std::collections::HashMap;

use data::models::NewsItem;

use crate::hours;

/// Every story is treated as if it had spent this long at its source's usual pace before
/// it was posted. A few early votes then say little, as in Hacker News's `age + 2`.
const HEAD_START_HOURS: f64 = 2.0;

/// Shortest time to divide by, so that one vote in the first minute is not sixty an hour
const MIN_AGE_HOURS: f64 = 0.5;

/// With fewer stories there is no telling what is usual at a source
const MIN_STORIES: usize = 5;

/// A story this many times as fast as usual is rising
const RISING_PACE: f64 = 3.0;

/// The usual engagement per hour at each connector
pub(crate) struct UsualPace(HashMap<String, f64>);

#[derive(Debug, Clone, Copy)]
pub(crate) struct Popularity {
    /// From 0, through 0.5 for usual or unknown, to 1
    pub level: f64,
    pub pace: Option<f64>,
    pub rising: bool,
}

impl UsualPace {
    pub fn of(items: &[NewsItem]) -> Self {
        let mut paces: HashMap<String, Vec<f64>> = HashMap::new();
        for item in items {
            if let Some(engagement) = item.engagement() {
                let pace = engagement / age(item).max(MIN_AGE_HOURS);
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
            rising: false,
        };
        let usual = self.0.get(&item.connector).copied().unwrap_or(0.0);
        let Some(engagement) = item.engagement().filter(|_| usual > 0.0) else {
            return unknown;
        };
        let overall = (HEAD_START_HOURS * usual + engagement) / (HEAD_START_HOURS + age(item));
        // Lately matters more than overall, as far as an earlier fetch shows it
        let current = item.earlier.map_or(overall, |earlier| {
            let gained = (engagement - earlier.engagement).max(0.0);
            let elapsed = hours(item.fetched_at - earlier.at);
            (HEAD_START_HOURS * overall + gained) / (HEAD_START_HOURS + elapsed)
        });
        let pace = current / usual;
        Popularity {
            level: pace / (pace + 1.0),
            pace: Some(pace),
            rising: pace >= RISING_PACE,
        }
    }
}

impl Popularity {
    /// The level given a second source. Sites copy links from each other, so the second
    /// one closes only part of the gap.
    pub fn confirmed_by(&self, other: &Self) -> f64 {
        self.level + (1.0 - self.level) * other.level / 2.0
    }
}

/// The age of a story when its points were counted
fn age(item: &NewsItem) -> f64 {
    hours(item.fetched_at - item.published_at)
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
