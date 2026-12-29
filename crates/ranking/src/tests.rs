use super::*;
use chrono::Duration;
use config::feed::ConnectorConfig;
use data::models::{Snapshot, Story};

fn now() -> DateTime<Utc> {
    DateTime::from_timestamp(1_800_000_000, 0).unwrap()
}

/// A story with an address of its own
fn story(connector: &str, headline: &str, hours_old: i64, score: Option<u32>) -> NewsItem {
    let story = Story {
        headline: headline.to_string(),
        url: Some(format!("https://{connector}.example/{headline}")),
        score,
        published_at: Some(now() - Duration::hours(hours_old)),
        ..Story::default()
    };
    NewsItem::new(story, connector, now())
}

fn config(topics: &[(&str, f64)]) -> Config {
    let mut config = Config::default();
    config.interests.topics = topics.iter().map(|(t, w)| (t.to_string(), *w)).collect();
    config.ranking.diversity = 0.0;
    config.ranking.explore = 0.0;
    config
}

fn ranked(items: &[NewsItem], config: &Config, view: View) -> Vec<Ranked> {
    rank(items, &Profile::new(config), view, 50, now())
}

fn headlines(ranked: &[Ranked]) -> Vec<&str> {
    ranked.iter().map(|r| r.item.headline.as_str()).collect()
}

fn for_you(items: &[NewsItem], config: &Config) -> Vec<String> {
    let ranked = ranked(items, config, View::ForYou);
    headlines(&ranked).into_iter().map(String::from).collect()
}

#[test]
fn sources_of_different_size_compete_on_equal_terms() {
    let mut items: Vec<_> = (0..5)
        .map(|n| story("big", &format!("big {n}"), 4, Some(500)))
        .collect();
    items.push(story("big", "big hit", 4, Some(2000)));
    items.extend((0..5).map(|n| story("small", &format!("small {n}"), 4, Some(10))));
    items.push(story("small", "small hit", 4, Some(60)));

    let order = for_you(&items, &config(&[]));
    assert_eq!(order[..2], ["small hit", "big hit"]);
}

#[test]
fn a_few_early_votes_do_not_beat_a_proven_story() {
    let mut items: Vec<_> = (0..5)
        .map(|n| story("site", &format!("usual {n}"), 6, Some(80)))
        .collect();
    items.push(story("site", "proven", 6, Some(800)));
    items.push(NewsItem {
        published_at: now() - Duration::minutes(3),
        ..story("site", "just posted", 0, Some(4))
    });
    let result = ranked(&items, &config(&[]), View::Rising);
    assert_eq!(headlines(&result)[0], "proven");
    assert!(result[0].rising);
    let new = result.iter().find(|r| r.item.headline == "just posted");
    let pace = new.unwrap().pace.unwrap();
    assert!((0.9..1.5).contains(&pace), "{pace}");
}

#[test]
fn a_usual_story_has_the_usual_pace_at_any_age() {
    // Votes come in quickly at first and have almost stopped after two days
    let items: Vec<_> = [
        (1, 959),
        (2, 1842),
        (5, 4089),
        (10, 6785),
        (24, 10376),
        (72, 11970),
    ]
    .map(|(age, votes)| story("site", &format!("{age}"), age, Some(votes)))
    .into();
    for r in ranked(&items, &config(&[]), View::Rising) {
        let pace = r.pace.unwrap();
        assert!((pace - 1.0).abs() < 0.001, "{}: {pace}", r.item.headline);
    }
}

#[test]
fn what_happened_lately_counts_more_than_the_total() {
    let mut items: Vec<_> = (0..5)
        .map(|n| story("site", &format!("usual {n}"), 10, Some(100)))
        .collect();
    items.push(story("site", "seen once", 10, Some(200)));
    let earlier = |engagement| {
        Some(Snapshot {
            at: now() - Duration::hours(3),
            engagement,
        })
    };
    items.push(NewsItem {
        earlier: earlier(20.0),
        ..story("site", "taking off", 10, Some(200))
    });
    items.push(NewsItem {
        earlier: earlier(200.0),
        ..story("site", "stalled", 10, Some(200))
    });
    let result = ranked(&items, &config(&[]), View::Rising);
    assert_eq!(headlines(&result)[..2], ["taking off", "seen once"]);
    // Twice the usual total is worth no more than the usual pace once it stops growing
    let stalled = result.iter().find(|r| r.item.headline == "stalled");
    let pace = stalled.unwrap().pace.unwrap();
    assert!((0.9..1.1).contains(&pace), "{pace}");
}

#[test]
fn an_old_hit_is_popular_but_no_longer_rising() {
    let mut items: Vec<_> = (0..5)
        .map(|n| story("site", &format!("usual {n}"), 10, Some(100)))
        .collect();
    items.push(story("site", "today", 20, Some(1500)));
    items.push(story("site", "two days ago", 48, Some(1500)));
    let result = ranked(&items, &config(&[]), View::Latest);
    let find = |headline: &str| result.iter().find(|r| r.item.headline == headline).unwrap();
    assert!(find("today").rising);
    let old = find("two days ago");
    assert!(!old.rising && old.pace.unwrap() > 3.0, "{:?}", old.pace);
}

#[test]
fn virality_moves_between_interests_and_popularity() {
    let mut items: Vec<_> = (0..5)
        .map(|n| story("site", &format!("usual {n}"), 4, Some(100)))
        .collect();
    items.push(story("site", "celebrity news", 4, Some(1000)));
    items.push(story("site", "rust release", 4, Some(50)));

    let mut config = config(&[("rust", 1.0)]);
    for (virality, first) in [(0.0, "rust release"), (1.0, "celebrity news")] {
        config.ranking.virality = virality;
        assert_eq!(for_you(&items, &config)[0], first, "{virality}");
    }
}

#[test]
fn unwanted_topics_sink_and_muted_words_hide() {
    let items = [
        story("site", "crypto rally", 1, None),
        story("site", "gardening", 2, None),
        story("site", "Sponsored: buy this", 1, None),
    ];
    let mut config = config(&[("crypto", -1.0)]);
    config.interests.mute = vec!["sponsored".to_string(), " ".to_string()];
    assert_eq!(for_you(&items, &config), ["gardening", "crypto rally"]);
    let latest = ranked(&items, &config, View::Latest);
    assert_eq!(headlines(&latest), ["crypto rally", "gardening"]);
}

#[test]
fn stories_fade_with_age_and_future_dates_count_as_now() {
    let items = [
        story("site", "yesterday", 24, None),
        story("site", "tomorrow", -24, None),
        story("site", "this morning", 6, None),
    ];
    assert_eq!(
        for_you(&items, &config(&[])),
        ["tomorrow", "this morning", "yesterday"]
    );
    let profile = Profile::new(&config(&[]));
    assert_eq!(profile.freshness(&items[0], now()), 0.5);
    assert_eq!(profile.freshness(&items[1], now()), 1.0);
}

#[test]
fn one_story_on_two_sites_is_shown_once_and_ranks_higher() {
    let mut items = vec![
        story("hn", "a", 4, Some(100)),
        story("hn", "b", 4, Some(110)),
        story("hn", "c", 4, Some(100)),
        story("lobsters", "x", 4, Some(10)),
        story("lobsters", "a again", 4, Some(10)),
        story("lobsters", "y", 4, Some(10)),
        story("hn", "d", 4, Some(100)),
        story("hn", "e", 4, Some(100)),
    ];
    items[4].url = Some("https://www.hn.example/a/?utm_source=lobsters".to_string());
    items[4].tags = vec!["rust".to_string()];

    let result = ranked(&items, &config(&[("rust", 0.01)]), View::Rising);
    assert_eq!(result.len(), 7);
    assert_eq!(result[0].item.headline, "a");
    assert_eq!(result[0].also_on, ["lobsters"]);
    assert_eq!(result[0].topics, ["rust"]);
    assert_eq!(
        result[0].reasons(),
        "matches rust · 1.0x the usual pace · also on lobsters"
    );
}

#[test]
fn sources_without_points_are_not_shut_out() {
    let mut items: Vec<_> = (0..5)
        .map(|n| story("site", &format!("usual {n}"), 4, Some(100)))
        .collect();
    items.push(story("site", "slow", 4, Some(1)));
    items.push(story("blog", "blog post", 3, None));
    let result = ranked(&items, &config(&[]), View::ForYou);
    assert_eq!(headlines(&result)[0], "blog post");
    assert_eq!((result[0].pace, result[0].rising), (None, false));
}

#[test]
fn a_few_stories_do_not_show_what_is_usual() {
    let mut items: Vec<_> = (0..4)
        .map(|n| story("site", &format!("story {n}"), 4, Some(n * 100)))
        .collect();
    let paces = |items: &[NewsItem]| {
        let ranked = ranked(items, &config(&[]), View::Latest);
        ranked.iter().filter(|r| r.pace.is_some()).count()
    };
    assert_eq!(paces(&items), 0);
    items.push(story("site", "fifth", 4, Some(100)));
    assert_eq!(paces(&items), 5);
}

#[test]
fn a_connector_can_count_more_or_less() {
    let items = [story("a", "one", 1, None), story("b", "two", 1, None)];
    let mut config = config(&[]);
    for (weight, first) in [(3.0, "two"), (0.1, "one"), (f64::NAN, "one"), (-1.0, "one")] {
        let mut b = ConnectorConfig::new("b");
        b.weight = weight;
        config.connectors = vec![b];
        assert_eq!(for_you(&items, &config)[0], first, "{weight}");
    }
}

#[test]
fn diversity_spreads_sources_and_similar_headlines() {
    let items = [
        story("a", "Kernel release adds scheduler", 1, None),
        story("a", "Kernel release adds scheduler support", 1, None),
        story("a", "Gardening in winter", 2, None),
        story("b", "Bread baking basics", 4, None),
    ];
    let mut config = config(&[]);
    assert_eq!(for_you(&items, &config)[3], "Bread baking basics");
    config.ranking.diversity = 1.0;
    let order = for_you(&items, &config);
    assert_eq!(order[1], "Bread baking basics");
    assert_eq!(order[3], "Kernel release adds scheduler support");
}

#[test]
fn some_places_go_to_popular_stories_outside_the_interests() {
    let mut items: Vec<_> = (0..8)
        .map(|n| story("site", &format!("rust {n}"), 4, Some(100)))
        .collect();
    items.push(story("site", "cooking", 4, Some(50)));
    items.push(story("site", "moon landing", 4, Some(200)));

    let mut config = config(&[("rust", 3.0)]);
    config.ranking.virality = 0.2;
    config.ranking.explore = 0.25;
    let result = ranked(&items, &config, View::ForYou);
    assert_eq!(headlines(&result)[3], "moon landing");
    assert!(result[3].discovery);
    assert!(result[3]
        .reasons()
        .starts_with("popular, outside your interests"));
    assert_eq!(result.iter().filter(|r| r.discovery).count(), 2);

    // Without topics nothing is outside them
    config.interests.topics.clear();
    let result = ranked(&items, &config, View::ForYou);
    assert!(result.iter().all(|r| !r.discovery));
}

#[test]
fn the_projects_view_shows_only_what_fits_a_project() {
    let mut items: Vec<_> = (0..8)
        .map(|n| story("site", &format!("other {n}"), 4, Some(500)))
        .collect();
    items.push(story("site", "rust quiet", 4, Some(50)));
    items.push(story("site", "rust hit", 4, Some(2000)));
    // Leads by interest, so a place for discovery would go to the quiet one
    items.push(story("site", "rust gardening", 4, Some(20)));
    items.push(story("site", "rust sponsored", 4, Some(2000)));

    let mut config = config(&[("gardening", 1.0)]);
    config.ranking.explore = 0.5;
    config.interests.mute = vec!["sponsored".to_string()];
    let mut profile = Profile::new(&config);
    let show = |profile: &Profile, view| rank(&items, profile, view, 50, now());
    assert!(show(&profile, View::Projects).is_empty());

    let named = |name: &str| Project {
        name: name.to_string(),
        words: vec!["Rust".to_string()],
    };
    profile.set_projects(&["a", "b", "c"].map(named));
    let result = show(&profile, View::Projects);
    assert_eq!(
        headlines(&result),
        ["rust hit", "rust gardening", "rust quiet"]
    );
    assert!(result.iter().all(|r| !r.discovery));
    let reasons = result[0].reasons();
    assert!(
        reasons.starts_with("fits a (rust), b (rust) and 1 more · "),
        "{reasons}"
    );

    // The other views are about the reader's topics
    let result = show(&profile, View::ForYou);
    assert_eq!(result.len(), 11);
    assert!(result.iter().all(|r| r.projects.is_empty()));
}

#[test]
fn the_order_does_not_depend_on_the_order_of_arrival() {
    let mut items: Vec<_> = (0..20)
        .map(|n| story(["a", "b", "c"][n % 3], &format!("story {n}"), 5, Some(10)))
        .collect();
    let config = Config::default();
    for view in [View::ForYou, View::Rising, View::Latest] {
        let before = ranked(&items, &config, view);
        items.reverse();
        let after = ranked(&items, &config, view);
        assert_eq!(headlines(&before), headlines(&after), "{view:?}");
    }
}

#[test]
fn extreme_settings_and_stories_are_harmless() {
    let mut config = config(&[("rust", f64::INFINITY), ("go", f64::NAN), ("c", -1e300)]);
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0] {
        config.ranking.virality = value;
        config.ranking.half_life_hours = value;
        config.ranking.diversity = value;
        config.ranking.explore = value;
        let items = [
            story("a", "rust go c", 0, Some(0)),
            story("a", "c", 100_000, Some(u32::MAX)),
            story("a", "x", -100_000, Some(0)),
        ];
        for view in [View::ForYou, View::Rising, View::Latest] {
            assert_eq!(ranked(&items, &config, view).len(), 3);
        }
        assert!(ranked(&[], &config, View::ForYou).is_empty());
    }
    let profile = Profile::new(&config);
    assert_eq!(rank(&[], &profile, View::ForYou, 0, now()).len(), 0);
}
