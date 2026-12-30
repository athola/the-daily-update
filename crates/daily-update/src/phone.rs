//! A web page of the news for a phone, and the same as JSON for a widget
//!
//! These are plain files, so whatever serves them needs no access to the app or its keys.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result};
use app::App;
use jiff::Timestamp;
use ranking::{Ranked, View};
use serde::Serialize;

/// The files that are the same for everyone
const FILES: [(&str, &[u8]); 4] = [
    ("index.html", include_bytes!("../phone/index.html")),
    ("terminal.html", include_bytes!("../phone/terminal.html")),
    (
        "app.webmanifest",
        include_bytes!("../phone/app.webmanifest"),
    ),
    ("icon.png", include_bytes!("../phone/icon.png")),
];

/// Everything the page and the widget show. Times are milliseconds since 1970.
#[derive(Serialize)]
struct Today {
    written: i64,
    views: Vec<ViewOfNews>,
    weather: Option<Weather>,
    stocks: Vec<Stock>,
    /// What could not be loaded or is out of date
    problems: Vec<String>,
}

#[derive(Serialize)]
struct ViewOfNews {
    name: &'static str,
    stories: Vec<Story>,
}

#[derive(Serialize)]
struct Story {
    title: String,
    url: Option<String>,
    /// Name of the connector
    from: String,
    /// Who published it, which for a feed of feeds is not the connector
    source: String,
    why: String,
    published: i64,
    score: Option<u32>,
    comments: Option<u32>,
    /// How fast it takes off, where 1 is usual at its source
    pace: Option<f64>,
    rising: bool,
}

#[derive(Serialize)]
struct Weather {
    place: String,
    fahrenheit: Option<f64>,
    condition: Option<String>,
    alert: Option<String>,
    alerts_unknown: bool,
    fetched: i64,
}

#[derive(Serialize)]
struct Stock {
    symbol: String,
    name: Option<String>,
    price: Option<f64>,
    change_percent: Option<f64>,
}

/// Write the page and its data into a folder, creating it if needed
pub fn write(app: &mut App, folder: &Path) -> Result<()> {
    create_private_folder(folder).with_context(|| format!("Failed to create {folder:?}"))?;
    let today = serde_json::to_vec(&today(app))?;
    for (name, content) in FILES.into_iter().chain([("today.json", today.as_slice())]) {
        // Replaced in one step, so a phone never reads half a file
        let unfinished = folder.join(format!("{name}.new"));
        write_private(&unfinished, content)
            .and_then(|()| fs::rename(&unfinished, folder.join(name)))
            .with_context(|| format!("Failed to write {name} into {folder:?}"))?;
    }
    Ok(())
}

/// Other users of this computer have no business with the reader's interests and stocks. A
/// folder that exists keeps its rights, since the reader may share it on purpose.
fn create_private_folder(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

fn write_private(path: &Path, content: &[u8]) -> io::Result<()> {
    // A leftover file could have wider permissions
    let _ = fs::remove_file(path);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(content)
}

/// The words of a program that the reader added can hold anything, so they stay in the log
fn hide_output_of_programs(app: &mut App) {
    for connector in &app.config.connectors {
        if !matches!(connector.kind.as_str(), "command" | "mcp") {
            continue;
        }
        if let Some(error) = app.errors.connectors.get_mut(connector.name()) {
            *error = "failed, see daily-update.log".to_string();
        }
    }
}

fn today(app: &mut App) -> Today {
    hide_output_of_programs(app);
    let first = app.view;
    let mut views = Vec::new();
    loop {
        views.push(ViewOfNews {
            name: view_name(app.view),
            stories: app.news.iter().map(story).collect(),
        });
        app.next_view();
        if app.view == first {
            break;
        }
    }

    let errors = &app.errors;
    let others = [
        errors.weather.as_deref().map(|e| ("Weather", e)),
        errors.stocks_panel().map(|e| ("Stocks", e)),
    ];
    let others = others.into_iter().flatten();
    let mut problems = errors.news_panel();
    problems.extend(others.map(|(what, error)| format!("{what}: {error}")));

    Today {
        written: Timestamp::now().as_millisecond(),
        views,
        weather: app.weather.as_ref().map(|weather| Weather {
            place: weather.location.clone(),
            fahrenheit: weather.temperature,
            condition: weather.condition.clone(),
            alert: weather.alert_title.clone(),
            alerts_unknown: weather.alerts_unavailable,
            fetched: weather.fetched_at.as_millisecond(),
        }),
        stocks: app
            .stocks
            .iter()
            .map(|stock| Stock {
                symbol: stock.symbol.clone(),
                name: stock.company_name().map(str::to_string),
                price: stock.price,
                change_percent: stock.change_percent,
            })
            .collect(),
        problems,
    }
}

fn view_name(view: View) -> &'static str {
    match view {
        View::ForYou => "For you",
        View::Rising => "Rising",
        View::Latest => "Latest",
        View::Projects => "Projects",
    }
}

fn story(ranked: &Ranked) -> Story {
    let item = &ranked.item;
    // Any other kind, such as `javascript:`, could run on the page
    let is_web = |url: &&String| url.starts_with("https://") || url.starts_with("http://");
    Story {
        title: item.headline.clone(),
        url: item.url.as_ref().filter(is_web).cloned(),
        from: item.connector.clone(),
        source: item.source.as_ref().unwrap_or(&item.connector).clone(),
        why: ranked.reasons(),
        published: item.published_at.as_millisecond(),
        score: item.score,
        comments: item.comments,
        pace: ranked.pace,
        rising: ranked.rising,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use config::settings::Config;
    use data::db::Database;
    use data::models::NewsItem;
    use data::test_helpers::{
        create_test_news_item, create_test_stock_data, create_test_weather_data,
    };
    use jiff::tz::TimeZone;
    use serde_json::{json, Value};

    fn app(config: &str, fill: impl Fn(&Database, &Config)) -> App {
        let config: Config = toml::from_str(config).unwrap();
        let db = Database::in_memory().unwrap();
        fill(&db, &config);
        App::new(config, db, TimeZone::UTC)
    }

    fn json_of(app: &mut App) -> Value {
        serde_json::to_value(today(app)).unwrap()
    }

    #[test]
    fn holds_every_view_and_panel() {
        let mut app = app("[[connectors]]\ntype = 'hackernews'", |db, config| {
            let item = NewsItem {
                connector: "hackernews".to_string(),
                url: Some("https://a.example/1".to_string()),
                score: Some(12),
                comments: Some(3),
                ..create_test_news_item("A <b>story</b>")
            };
            db.store_news(&[item]).unwrap();
            let place = &config.general.default_location;
            db.upsert_weather(&create_test_weather_data(place)).unwrap();
            db.set_watchlist(&["MSFT".to_string()]).unwrap();
            db.upsert_stocks(&[create_test_stock_data("MSFT")]).unwrap();
        });
        let before = app.view;
        let today = json_of(&mut app);

        let views = today["views"].as_array().unwrap();
        let names: Vec<&Value> = views.iter().map(|view| &view["name"]).collect();
        assert_eq!(names, ["For you", "Rising", "Latest"]);
        for view in views {
            let story = &view["stories"][0];
            assert_eq!(story["title"], "A <b>story</b>");
            assert_eq!(story["url"], "https://a.example/1");
            assert_eq!(story["from"], "hackernews");
            assert_eq!(
                (&story["score"], &story["comments"]),
                (&json!(12), &json!(3))
            );
        }
        assert_eq!(
            today["weather"]["place"],
            app.config.general.default_location
        );
        assert_eq!(today["stocks"][0]["symbol"], "MSFT");
        assert_eq!(today["stocks"][0]["price"], 150.0);
        assert_eq!(today["problems"], json!([]));
        assert_eq!(app.view, before);
    }

    #[test]
    fn github_adds_its_view() {
        let mut app = app("[github]\nuser = 'someone'", |_, _| ());
        let today = json_of(&mut app);
        assert_eq!(today["views"][3]["name"], "Projects");
    }

    #[test]
    fn only_web_addresses_become_links() {
        for (url, kept) in [
            ("https://a.example", true),
            ("http://a.example", true),
            ("javascript:alert(1)", false),
            ("data:text/html,x", false),
        ] {
            let item = NewsItem {
                url: Some(url.to_string()),
                ..create_test_news_item("Story")
            };
            assert_eq!(story(&item.into()).url.is_some(), kept, "{url}");
        }
    }

    #[test]
    fn a_story_keeps_its_pace_as_a_number() {
        let mut ranked: Ranked = create_test_news_item("Story").into();
        assert_eq!(story(&ranked).pace, None);
        ranked.pace = Some(3.5);
        assert_eq!(story(&ranked).pace, Some(3.5));
    }

    #[test]
    fn what_programs_print_is_not_published() {
        let connectors = "[[connectors]]\ntype = 'command'\nname = 'notes'\ncommand = 'x'
            [[connectors]]\ntype = 'mcp'\nname = 'tracker'\nurl = 'https://a.example'\ntool = 'x'
            [[connectors]]\ntype = 'hackernews'";
        let mut app = app(connectors, |_, _| ());
        for name in ["notes", "tracker", "hackernews"] {
            app.errors.connectors.insert(name.into(), "words".into());
        }
        let hidden = "failed, see daily-update.log";
        let expected = [
            "hackernews: words".to_string(),
            format!("notes: {hidden}"),
            format!("tracker: {hidden}"),
        ];
        assert_eq!(today(&mut app).problems, expected);
    }

    #[test]
    #[cfg(unix)]
    fn only_the_owner_can_read_the_files() {
        use std::os::unix::fs::PermissionsExt;
        let folder = std::env::temp_dir().join(format!("daily-phone-{}", std::process::id()));
        write(&mut app("", |_, _| ()), &folder).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let modes = (mode(&folder), mode(&folder.join("today.json")));
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(modes, (0o700, 0o600));
    }

    #[test]
    fn problems_name_their_panel() {
        let mut app = app("", |_, _| ());
        app.errors
            .connectors
            .insert("lobsters".into(), "down".into());
        app.errors.weather = Some("no key".into());
        app.errors.stocks = Some("limit reached".into());
        let expected = ["lobsters: down", "Weather: no key", "Stocks: limit reached"];
        assert_eq!(today(&mut app).problems, expected);
    }
}
