//! Orders the feed.
//!
//! A story's score is `weight × freshness × ((1 - v) × interest + v × popularity)`, where
//! `v` is the reader's `virality` setting. Weight is 1 unless the reader changes it, and
//! each other part lies between 0 and 1. Nothing here reads the clock, the network or the database, so the same stories always give the same
//! order. `docs/adr/009-feed-ranking.md` gives the reasons and sources.

mod interest;
mod popularity;
mod projects;
mod same_story;

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use config::settings::Config;
use data::models::{NewsItem, Project};

use interest::Interests;
use popularity::{Popularity, UsualPace};
use projects::Projects;
pub use same_story::same_page;

/// The reasons name this many projects and count the rest
const MAX_NAMED_PROJECTS: usize = 2;

/// The last places in which a repeated connector counts against a story
const RECENT_PLACES: usize = 5;

/// A story this many times as fast as usual is rising
const RISING_PACE: f64 = 3.0;

/// Most of the attention is spent by this age, so an older story has already risen
const RISING_MAX_AGE_HOURS: f64 = 24.0;

/// How much a full run of one connector counts, compared with a repeated headline
const SAME_CONNECTOR: f64 = 0.5;

/// Words this short say little about what a headline is about
const MIN_WORD_CHARS: usize = 4;

/// Which order to show
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    /// Interests and popularity, with some variety
    #[default]
    ForYou,
    /// What is taking off, whatever the reader's interests
    Rising,
    /// Newest first
    Latest,
    /// Only what concerns the reader's own projects, ordered as in `ForYou`
    Projects,
}

/// A story and why it is where it is
#[derive(Debug, Clone)]
pub struct Ranked {
    pub item: NewsItem,
    /// Other connectors that have the same story
    pub also_on: Vec<String>,
    /// The reader's topics that it matches
    pub topics: Vec<String>,
    /// The reader's projects that it concerns, in the view that asks for them, as text to
    /// show: "app (rust, tui)"
    pub projects: Vec<String>,
    /// How fast it gathers points and comments, as a multiple of what is usual at its source
    pub pace: Option<f64>,
    pub rising: bool,
    /// Whether it took a place kept for stories outside the reader's interests
    pub discovery: bool,
}

impl From<NewsItem> for Ranked {
    fn from(item: NewsItem) -> Self {
        Self {
            item,
            also_on: Vec::new(),
            topics: Vec::new(),
            projects: Vec::new(),
            pace: None,
            rising: false,
            discovery: false,
        }
    }
}

impl Ranked {
    /// Say in a few words why the story is where it is
    pub fn reasons(&self) -> String {
        let mut reasons = Vec::new();
        if !self.projects.is_empty() {
            let named = self.projects.iter().take(MAX_NAMED_PROJECTS);
            let named = named.cloned().collect::<Vec<_>>().join(", ");
            reasons.push(
                match self.projects.len().saturating_sub(MAX_NAMED_PROJECTS) {
                    0 => format!("fits {named}"),
                    more => format!("fits {named} and {more} more"),
                },
            );
        }
        if !self.topics.is_empty() {
            reasons.push(format!("matches {}", self.topics.join(", ")));
        }
        if self.discovery {
            let popular = self.pace.is_some_and(|pace| pace >= 1.0);
            let kind = if popular { "popular, " } else { "" };
            reasons.push(format!("{kind}outside your interests"));
        }
        if let Some(pace) = self.pace {
            reasons.push(format!("{pace:.1}x the usual pace"));
        }
        if !self.also_on.is_empty() {
            reasons.push(format!("also on {}", self.also_on.join(", ")));
        }
        if reasons.is_empty() {
            return "by age: no topic matches, no pace to compare".to_string();
        }
        reasons.join(" · ")
    }
}

/// What the reader has asked for
#[derive(Debug, Clone)]
pub struct Profile {
    interests: Interests,
    projects: Projects,
    weights: HashMap<String, f64>,
    virality: f64,
    half_life_hours: f64,
    diversity: f64,
    explore: f64,
}

impl Profile {
    /// Settings out of range are brought into it
    pub fn new(config: &Config) -> Self {
        let ranking = &config.ranking;
        Self {
            interests: Interests::new(&config.interests),
            projects: Projects::new(&config.github),
            weights: config
                .active_connectors()
                .into_iter()
                .flatten()
                .map(|c| (c.name().to_string(), c.weight()))
                .collect(),
            virality: within(ranking.virality, 0.0, 1.0, 0.5),
            half_life_hours: within(ranking.half_life_hours, 0.5, 24.0 * 365.0, 24.0),
            diversity: within(ranking.diversity, 0.0, 1.0, 0.0),
            explore: within(ranking.explore, 0.0, 0.5, 0.0),
        }
    }

    pub fn virality(&self) -> f64 {
        self.virality
    }

    pub fn set_virality(&mut self, virality: f64) {
        self.virality = within(virality, 0.0, 1.0, self.virality);
    }

    /// Replace the projects found on GitHub
    pub fn set_projects(&mut self, found: &[Project]) {
        self.projects.set(found);
    }

    /// Whether any project has words to look for
    pub fn has_projects(&self) -> bool {
        !self.projects.is_empty()
    }

    /// 1 for a new story, and half as much after each half-life
    fn freshness(&self, item: &NewsItem, now: DateTime<Utc>) -> f64 {
        0.5_f64.powf(hours(now - item.published_at) / self.half_life_hours)
    }
}

fn within(value: f64, min: f64, max: f64, if_nan: f64) -> f64 {
    if value.is_nan() {
        if_nan
    } else {
        value.clamp(min, max)
    }
}

/// Length in hours. A date in the future, from a clock that is wrong, counts as now.
fn hours(duration: chrono::Duration) -> f64 {
    duration.num_seconds().max(0) as f64 / 3600.0
}

struct Candidate {
    ranked: Ranked,
    /// Orders the places for the reader
    score: f64,
    /// Orders the places kept for discovery, and the rising view
    popular: f64,
    words: HashSet<String>,
    /// The closest match among the headlines already placed
    repetition: f64,
}

/// Order stories for a view, best first, and leave out the muted ones.
/// Copies of a story from several connectors become one. With a `source`, only the stories
/// of the connector with this name are left.
pub fn rank(
    items: &[NewsItem],
    profile: &Profile,
    view: View,
    source: Option<&str>,
    limit: usize,
    now: DateTime<Utc>,
) -> Vec<Ranked> {
    // Muted stories still show what is usual at their source
    let usual = UsualPace::of(items);
    let mut candidates: Vec<Candidate> = same_story::group(items)
        .into_iter()
        .filter(|copies| !copies.iter().any(|item| profile.interests.mutes(item)))
        // Only now, as another connector's copy can be the one that is muted
        .filter(|copies| copies.iter().any(|item| is_from(item, source)))
        .map(|copies| candidate(&copies, profile, view, source, &usual, now))
        .collect();

    // Later steps keep this order among equals, so the list never flickers
    candidates.sort_by(|a, b| newest_first(&a.ranked.item, &b.ranked.item));
    match view {
        View::Latest => {}
        View::Rising => candidates.sort_by(|a, b| b.popular.total_cmp(&a.popular)),
        View::ForYou => return place(candidates, profile, profile.explore, limit),
        View::Projects => {
            candidates.retain(|c| !c.ranked.projects.is_empty());
            // A place for something else would not fit in here
            return place(candidates, profile, 0.0, limit);
        }
    }
    candidates.truncate(limit);
    candidates.into_iter().map(|c| c.ranked).collect()
}

fn newest_first(a: &NewsItem, b: &NewsItem) -> Ordering {
    b.published_at
        .cmp(&a.published_at)
        .then_with(|| (&a.connector, &a.id).cmp(&(&b.connector, &b.id)))
}

fn is_from(item: &NewsItem, source: Option<&str>) -> bool {
    source.is_none_or(|source| item.connector == source)
}

/// Judge a story by its most popular copy from the chosen source, which is the one shown
fn candidate(
    copies: &[&NewsItem],
    profile: &Profile,
    view: View,
    source: Option<&str>,
    usual: &UsualPace,
    now: DateTime<Utc>,
) -> Candidate {
    let mut rated: Vec<(&NewsItem, Popularity)> = copies
        .iter()
        .map(|item| (*item, usual.popularity(item)))
        .collect();
    rated.sort_by(|(item, a), (other, b)| {
        let by_source = is_from(other, source).cmp(&is_from(item, source));
        let by_level = by_source.then(b.level.total_cmp(&a.level));
        by_level.then_with(|| newest_first(item, other))
    });
    let (best, popularity) = rated[0];

    let others = &rated[1..];
    let also_on = others.iter().map(|(i, _)| i.connector.clone()).collect();
    // Two lists of one site count the same votes
    let elsewhere = |i: &NewsItem| i.source.is_none() || i.source != best.source;
    let level = match others.iter().find(|(item, _)| elsewhere(item)) {
        Some((_, second)) => popularity.confirmed_by(second),
        None => popularity.level,
    };

    let interest = profile.interests.in_story(copies);
    let weight = copies
        .iter()
        .filter_map(|item| profile.weights.get(&item.connector).copied())
        .reduce(f64::max)
        .unwrap_or(1.0);

    let scale = weight * profile.freshness(best, now);
    let blend = (1.0 - profile.virality) * interest.level + profile.virality * level;
    Candidate {
        score: scale * blend,
        popular: scale * level,
        words: words(&best.headline),
        repetition: 0.0,
        ranked: Ranked {
            also_on,
            topics: interest.topics,
            projects: match view {
                View::Projects => profile.projects.in_story(copies),
                _ => Vec::new(),
            },
            pace: popularity.pace,
            rising: best.dated
                && popularity.pace.is_some_and(|pace| pace >= RISING_PACE)
                && hours(now - best.published_at) <= RISING_MAX_AGE_HOURS,
            ..Ranked::from(best.clone())
        },
    }
}

/// Fill the places one by one. Each story counts less the more it repeats those already
/// placed, as in maximal marginal relevance, and every so often a place goes to the most
/// popular story that matches none of the reader's topics.
fn place(
    mut candidates: Vec<Candidate>,
    profile: &Profile,
    explore: f64,
    limit: usize,
) -> Vec<Ranked> {
    // Without topics nothing is outside them
    let explore = if profile.interests.has_topics() {
        explore
    } else {
        0.0
    };
    let kept_among_first = |places: usize| (places as f64 * explore).floor();
    let mut placed: Vec<Ranked> = Vec::new();
    while placed.len() < limit && !candidates.is_empty() {
        let recent = &placed[placed.len().saturating_sub(RECENT_PLACES)..];
        let value = |c: &Candidate, score: f64| {
            let same = recent
                .iter()
                .filter(|r| r.item.connector == c.ranked.item.connector)
                .count();
            let run = SAME_CONNECTOR * same as f64 / RECENT_PLACES as f64;
            score * (1.0 - profile.diversity * run.max(c.repetition))
        };
        let best = position_of_max(&candidates, |c| Some(value(c, c.score)));
        let kept_for_discovery =
            kept_among_first(placed.len() + 1) > kept_among_first(placed.len());
        let discovery = kept_for_discovery
            .then(|| {
                position_of_max(&candidates, |c| {
                    c.ranked.topics.is_empty().then(|| value(c, c.popular))
                })
            })
            .flatten();
        let Some(index) = discovery.or(best) else {
            break;
        };
        let mut chosen = candidates.remove(index);
        // It may have earned the place anyway
        chosen.ranked.discovery = discovery.is_some() && discovery != best;
        for other in &mut candidates {
            let similar = similarity(&other.words, &chosen.words);
            other.repetition = other.repetition.max(similar);
        }
        placed.push(chosen.ranked);
    }
    placed
}

/// The first of the candidates with the highest value, among those that have one
fn position_of_max(
    candidates: &[Candidate],
    value: impl Fn(&Candidate) -> Option<f64>,
) -> Option<usize> {
    candidates
        .iter()
        .enumerate()
        .filter_map(|(index, candidate)| Some((index, value(candidate)?)))
        .max_by(|(i, a), (j, b)| a.total_cmp(b).then(j.cmp(i)))
        .map(|(index, _)| index)
}

fn words(headline: &str) -> HashSet<String> {
    headline
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.chars().count() >= MIN_WORD_CHARS)
        .map(str::to_lowercase)
        .collect()
}

/// Share of the words of both headlines that they have in common
fn similarity(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    let common = a.intersection(b).count();
    let all = a.len() + b.len() - common;
    common as f64 / all.max(1) as f64
}

#[cfg(test)]
mod tests;
