//! A web page of the news for a phone, and the same as JSON for a widget
//!
//! These are plain files, so whatever serves them needs no access to the app or its keys.

use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{bail, Context, Result};
use app::App;
use data::models::Alerts;
use jiff::Timestamp;
use ranking::{Ranked, View, RISING_PACE};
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
    /// When this file was written, whether or not anything new was fetched
    written: i64,
    /// When a connector last answered, which is how old the news is
    fetched: Option<i64>,
    /// From this pace a story can count as rising
    rising_pace: f64,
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
    /// Why there are no stories, if so
    empty: Option<String>,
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
    /// Whether the source gave the date. If not, `published` is when the story was first seen.
    dated: bool,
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
    fetched: i64,
}

/// Write the page and its data into a folder, creating it if needed. `warnings` are problems
/// that the app does not know of.
pub fn write(app: &App, warnings: Vec<String>, folder: &Path) -> Result<()> {
    let today = serde_json::to_vec(&today(app, warnings))?;
    write_files(folder, &today)
}

/// Say on the page that the last try failed. The news on it stays, with its own time.
pub fn write_failure(folder: &Path) -> Result<()> {
    let old = fs::read(folder.join("today.json")).ok();
    let old = old.and_then(|old| serde_json::from_slice(&old).ok());
    // The reason can hold paths and settings, so it stays in the log
    let problem = "The last update failed, see daily-update.log";
    let mut today: serde_json::Value = match old {
        Some(old) => old,
        None => serde_json::to_value(Today {
            written: Timestamp::now().as_millisecond(),
            fetched: None,
            rising_pace: RISING_PACE,
            views: vec![ViewOfNews {
                name: view_name(View::default()),
                stories: Vec::new(),
                empty: Some("No news was saved.".to_string()),
            }],
            weather: None,
            stocks: Vec::new(),
            problems: Vec::new(),
        })?,
    };
    today["problems"] = [problem].into();
    write_files(folder, &serde_json::to_vec(&today)?)
}

fn write_files(folder: &Path, today: &[u8]) -> Result<()> {
    create_private_folder(folder).with_context(|| format!("Failed to create {folder:?}"))?;
    refuse_other_site(folder)?;
    for (name, content) in FILES.into_iter().chain([("today.json", today)]) {
        // Replaced in one step, so a phone never reads half a file
        let unfinished = folder.join(format!("{name}.new"));
        write_private(&unfinished, content)
            .and_then(|()| fs::rename(&unfinished, folder.join(name)))
            .with_context(|| format!("Failed to write {name} into {folder:?}"))?;
    }
    Ok(())
}

/// A typing error in the folder must not replace the start page of a website
pub fn refuse_other_site(folder: &Path) -> Result<()> {
    let page = folder.join("index.html");
    match fs::read(&page) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("Failed to read {page:?}")),
        // Any version of the page has this title
        Ok(old) if String::from_utf8_lossy(&old).contains("<title>The Daily Update</title>") => {
            Ok(())
        }
        Ok(_) => bail!("{page:?} is another website, so nothing is written there"),
    }
}

/// Other users of this computer have no business with the reader's interests and stocks. A
/// folder that exists keeps its rights, but the files in it are always private.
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

/// What could not be loaded or is out of date. The words of a program that the reader added
/// can hold anything, so they stay in the log.
fn problems(app: &App) -> Vec<String> {
    let mut errors = app.errors.clone();
    for connector in &app.config.connectors {
        if !connector.has_private_errors() {
            continue;
        }
        if let Some(error) = errors.connectors.get_mut(connector.name()) {
            *error = "failed, see daily-update.log".to_string();
        }
    }
    let weather = errors.weather.as_deref().map(|e| ("Weather", e));
    let stocks = errors.stocks_panel().into_iter().map(|e| ("Stocks", e));
    let others = weather.into_iter().chain(stocks);
    let mut problems = errors.news_panel();
    problems.extend(others.map(|(what, error)| format!("{what}: {error}")));
    problems
}

fn today(app: &App, mut warnings: Vec<String>) -> Today {
    let views = app.views().into_iter().map(|view| {
        let stories: Vec<Story> = app.ranked(view).iter().map(story).collect();
        ViewOfNews {
            name: view_name(view),
            empty: stories.is_empty().then(|| app.why_empty(view).0),
            stories,
        }
    });
    warnings.extend(problems(app));
    Today {
        written: Timestamp::now().as_millisecond(),
        fetched: app.news_fetched().map(Timestamp::as_millisecond),
        rising_pace: RISING_PACE,
        views: views.collect(),
        weather: app.weather.as_ref().map(|weather| Weather {
            place: weather.location.clone(),
            fahrenheit: weather.temperature,
            condition: weather.condition.clone(),
            alert: weather.alerts.active().map(|alert| alert.title.clone()),
            alerts_unknown: weather.alerts == Alerts::Unknown,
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
                fetched: stock.fetched_at.as_millisecond(),
            })
            .collect(),
        problems: warnings,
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
        source: item.publisher().to_string(),
        why: ranked.reasons(),
        published: item.published_at.as_millisecond(),
        dated: item.dated,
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
    use data::models::{Alert, NewsItem, StockData, WeatherData};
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

    /// The names of all fields, also in the first item of each list
    fn shape(value: &Value) -> Value {
        match value {
            Value::Object(fields) => {
                let fields = fields.iter();
                fields
                    .map(|(name, value)| (name.clone(), shape(value)))
                    .collect()
            }
            Value::Array(items) => items.first().map(shape).into_iter().collect(),
            _ => Value::Null,
        }
    }

    #[test]
    fn the_buttons_of_the_terminal_page_are_keys_of_the_app() {
        let mut app = app("", |_, _| ());
        app.help_open = true;
        let backend = ratatui::backend::TestBackend::new(80, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| ui::layout::render(frame, &app))
            .unwrap();
        let help = terminal.backend().to_string();

        let page = include_str!("../phone/terminal.html");
        // ["View", "m", "View: the next"]
        let buttons = page.split("[\"").skip(1);
        let keys = buttons.filter_map(|button| button.split("\", \"").nth(1));
        let keys: Vec<&str> = keys.filter(|key| key.trim().len() == 1).collect();
        assert_eq!(keys.len(), 7, "{keys:?}");
        for key in keys {
            assert!(
                help.contains(&format!("│{key}   ")),
                "{key} is not in\n{help}"
            );
        }
    }

    fn json_of(app: &App) -> Value {
        serde_json::to_value(today(app, Vec::new())).unwrap()
    }

    /// Where the page and the widget get everything from, so each value is compared
    #[test]
    fn the_whole_export_is_as_expected() {
        let start = Timestamp::now().as_millisecond();
        let ago = |minutes: i64| start - minutes * 60_000;
        let time = |minutes| Timestamp::from_millisecond(ago(minutes)).unwrap();
        let post = |id: &str, minutes, score| NewsItem {
            connector: "hackernews".to_string(),
            id: id.to_string(),
            headline: format!("The <b>{id}</b> story"),
            url: Some(format!("https://a.example/{id}")),
            score: Some(score),
            comments: None,
            published_at: time(minutes),
            fetched_at: time(30),
            ..create_test_news_item("")
        };
        let config = "[general]\ndefault_location = 'Boston, MA'
            [interests.topics]\nhit = 1
            [[connectors]]\ntype = 'hackernews'\n[[connectors]]\ntype = 'lobsters'";
        let app = app(config, |db, _| {
            // Five make clear what is usual, and the sixth stands out
            let mut posts = vec![post("hit", 300, 900)];
            posts.extend((1..=5).map(|n| post(&format!("usual {n}"), 300 + n, 10)));
            db.store_news(&posts).unwrap();
            db.store_news(&[NewsItem {
                connector: "lobsters".to_string(),
                source: None,
                url: Some("javascript:alert(1)".to_string()),
                comments: Some(3),
                dated: false,
                fetched_at: time(20),
                ..post("undated", 90, 1)
            }])
            .unwrap();
            db.upsert_weather(&WeatherData {
                alerts: Alerts::Active(Alert {
                    title: "Flood Warning".to_string(),
                    description: "Water".to_string(),
                    severity: "Severe".to_string(),
                }),
                fetched_at: time(40),
                ..create_test_weather_data("Boston, MA")
            })
            .unwrap();
            for symbol in ["MSFT", "ZZZ"] {
                db.add_to_watchlist(symbol).unwrap();
            }
            db.upsert_stocks(&[
                StockData {
                    fetched_at: time(50),
                    ..create_test_stock_data("MSFT")
                },
                StockData {
                    name: Some("ZZZ".to_string()),
                    price: None,
                    change_percent: None,
                    fetched_at: time(60),
                    ..create_test_stock_data("ZZZ")
                },
            ])
            .unwrap();
        });

        let mut today = json_of(&app);
        // The tests of the page and the widget use this file
        let sample = include_str!("../tests/phone/today.json");
        assert_eq!(shape(&today), shape(&serde_json::from_str(sample).unwrap()));

        let written = today["written"].take().as_i64().unwrap();
        // The clock can be set back in the meantime
        assert!((written - start).abs() < 60_000, "{written}");

        let mut views = today["views"].take();
        let views = views.as_array_mut().unwrap();
        for (view, name) in views.iter().zip(["For you", "Rising", "Latest"]) {
            assert_eq!(
                (&view["name"], &view["empty"]),
                (&json!(name), &json!(null))
            );
            assert_eq!(view["stories"].as_array().unwrap().len(), 7, "{name}");
        }
        assert_eq!(views.len(), 3);

        // The pace depends on the moment
        let mut hit = views[1]["stories"][0].take();
        let pace = hit["pace"].take().as_f64().unwrap();
        assert!(pace >= RISING_PACE, "{pace}");
        let expected = json!({
            "title": "The <b>hit</b> story", "url": "https://a.example/hit",
            "from": "hackernews", "source": "Test Source",
            "why": format!("matches hit · {pace:.1}x the usual pace"),
            "published": ago(300), "dated": true, "score": 900, "comments": null,
            "pace": null, "rising": true,
        });
        assert_eq!(hit, expected);
        let mut undated = views[2]["stories"][0].take();
        for depends_on_the_moment in ["pace", "why"] {
            undated[depends_on_the_moment].take();
        }
        let expected = json!({
            "title": "The <b>undated</b> story", "url": null,
            "from": "lobsters", "source": "lobsters", "why": null,
            "published": ago(90), "dated": false, "score": 1, "comments": 3,
            "pace": null, "rising": false,
        });
        assert_eq!(undated, expected);

        let expected = json!({
            "written": null, "fetched": ago(20), "rising_pace": 3.0, "views": null,
            "weather": {
                "place": "Boston, MA", "fahrenheit": 72.5, "condition": "Sunny",
                "alert": "Flood Warning", "alerts_unknown": false, "fetched": ago(40),
            },
            "stocks": [
                {"symbol": "MSFT", "name": "MSFT Inc.", "price": 150.0, "change_percent": 1.5,
                 "fetched": ago(50)},
                {"symbol": "ZZZ", "name": null, "price": null, "change_percent": null,
                 "fetched": ago(60)},
            ],
            "problems": [],
        });
        assert_eq!(today, expected);
    }

    #[test]
    fn missing_data_is_not_shown_as_no_news() {
        let app = app("[general]\ndefault_location = 'Boston, MA'", |db, _| {
            db.upsert_weather(&WeatherData {
                alerts: Alerts::Unknown,
                ..create_test_weather_data("Boston, MA")
            })
            .unwrap();
        });
        let today = json_of(&app);
        assert_eq!(today["fetched"], json!(null));
        assert_eq!(today["weather"]["alert"], json!(null));
        assert_eq!(today["weather"]["alerts_unknown"], json!(true));
        let why = "No sources. Add [[connectors]] to the config file.";
        assert_eq!(today["views"][0]["empty"], why);
    }

    #[test]
    fn github_adds_its_view() {
        let config = "[github]\nuser = 'someone'\n[[connectors]]\ntype = 'hackernews'";
        let app = app(config, |_, _| ());
        let today = json_of(&app);
        assert_eq!(today["views"][3]["name"], "Projects");
        assert_eq!(today["views"][3]["empty"], "No GitHub projects were found.");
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
        assert_eq!(today(&app, Vec::new()).problems, expected);
    }

    /// A folder for one test, which is removed after it
    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("daily-phone-{}-{name}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }

        fn write(&self) {
            write(&app("", |_, _| ()), Vec::new(), &self.0).unwrap();
        }

        fn today(&self) -> Value {
            serde_json::from_slice(&fs::read(self.0.join("today.json")).unwrap()).unwrap()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    #[cfg(unix)]
    fn only_the_owner_can_read_the_files() {
        use std::os::unix::fs::PermissionsExt;
        let folder = Folder::new("rights");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        folder.write();
        assert_eq!(mode(&folder.0), 0o700);

        // Left by a run that was interrupted, with the wrong rights
        let leftover = folder.0.join("today.json.new");
        fs::write(&leftover, "half").unwrap();
        fs::set_permissions(&leftover, PermissionsExt::from_mode(0o644)).unwrap();
        folder.write();
        assert!(!leftover.exists());
        for (name, _) in FILES.into_iter().chain([("today.json", &b""[..])]) {
            assert_eq!(mode(&folder.0.join(name)), 0o600, "{name}");
        }
        assert_eq!(folder.today()["problems"], json!([]));
    }

    #[test]
    #[cfg(unix)]
    fn a_phone_that_is_reading_gets_the_whole_old_file() {
        use std::io::Read;
        let folder = Folder::new("replace");
        folder.write();
        let old = fs::read(folder.0.join("today.json")).unwrap();
        let mut reader = fs::File::open(folder.0.join("today.json")).unwrap();
        write_files(&folder.0, b"{}").unwrap();
        let mut seen = Vec::new();
        reader.read_to_end(&mut seen).unwrap();
        assert_eq!(seen, old);
        assert_eq!(folder.today(), json!({}));
    }

    #[test]
    fn another_website_is_not_replaced() {
        let folder = Folder::new("site");
        fs::create_dir_all(&folder.0).unwrap();
        let page = folder.0.join("index.html");
        fs::write(&page, "<title>My garden</title>").unwrap();
        let error = write(&app("", |_, _| ()), Vec::new(), &folder.0).unwrap_err();
        assert!(error.to_string().contains("another website"), "{error}");
        assert_eq!(fs::read(&page).unwrap(), b"<title>My garden</title>");
        assert!(!folder.0.join("today.json").exists());
    }

    #[test]
    fn a_failure_is_reported_beside_the_old_news() {
        let folder = Folder::new("failure");
        let failed = json!(["The last update failed, see daily-update.log"]);
        write_failure(&folder.0).unwrap();
        assert_eq!(folder.today()["problems"], failed);
        assert_eq!(folder.today()["views"][0]["empty"], "No news was saved.");

        folder.write();
        let mut expected = folder.today();
        expected["problems"] = failed;
        write_failure(&folder.0).unwrap();
        assert_eq!(folder.today(), expected);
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
        assert_eq!(today(&app, Vec::new()).problems, expected);
    }
}
