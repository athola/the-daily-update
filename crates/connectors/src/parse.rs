//! Finding stories in whatever a source sends: RSS, Atom, JSON Feed or other JSON

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use data::models::{clean_text, Story};
use feed_rs::model::{Entry, Text};
use serde::Deserialize;
use serde_json::Value;

use crate::ConnectorError;

/// Where JSON that is not a JSON Feed keeps its stories. Each path is a key, or a JSON
/// Pointer such as `/data/children` if it starts with a slash. What is left out is looked
/// for under common names.
#[derive(Default)]
pub(crate) struct Mapping {
    /// The list of stories
    pub items: Option<String>,
    pub fields: Fields,
}

/// Paths within one story
#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Fields {
    title: Option<String>,
    url: Option<String>,
    id: Option<String>,
    source: Option<String>,
    score: Option<String>,
    comments: Option<String>,
    published: Option<String>,
    tags: Option<String>,
}

const LISTS: &[&str] = &[
    "items", "stories", "articles", "posts", "entries", "results", "result", "hits", "data",
];
const TITLES: &[&str] = &[
    "title",
    "name",
    "headline",
    "summary",
    "content_text",
    "text",
];
const URLS: &[&str] = &["url", "link", "external_url", "href"];
const IDS: &[&str] = &["id", "guid", "short_id", "objectID"];
const SOURCES: &[&str] = &["source", "site", "publisher"];
const SCORES: &[&str] = &["score", "points", "ups", "votes", "upvotes", "likes"];
const COMMENTS: &[&str] = &[
    "comment_count",
    "comments_count",
    "num_comments",
    "descendants",
    "comments",
];
const DATES: &[&str] = &[
    "published_at",
    "date_published",
    "published",
    "created_at",
    "created_utc",
    "pubDate",
    "timestamp",
    "time",
    "date",
];
const TAGS: &[&str] = &["tags", "topics", "categories"];

/// Seconds since 1970 stay below this for thousands of years, and milliseconds are above
const FIRST_MILLISECONDS: f64 = 100_000_000_000.0;

/// Read up to `limit` stories
pub(crate) fn stories(
    body: &[u8],
    mapping: &Mapping,
    limit: usize,
) -> Result<Vec<Story>, ConnectorError> {
    let body = body.strip_prefix("\u{feff}".as_bytes()).unwrap_or(body);
    let body = body.trim_ascii_start();
    let (received, stories) = match body.first() {
        None => return Err(content("The answer is empty")),
        Some(b'<') => from_xml(body)?,
        Some(_) => from_json(body, mapping)?,
    };
    let stories: Vec<Story> = stories.into_iter().take(limit).collect();
    if stories.is_empty() && received > 0 {
        return Err(content(format!(
            "None of the {received} entries has a title"
        )));
    }
    Ok(stories)
}

fn content(message: impl Into<String>) -> ConnectorError {
    ConnectorError::Content(message.into())
}

fn from_xml(body: &[u8]) -> Result<(usize, Vec<Story>), ConnectorError> {
    let start = body[..body.len().min(15)].to_ascii_lowercase();
    if start.starts_with(b"<!doctype html") || start.starts_with(b"<html") {
        return Err(content("This is a web page, not a feed"));
    }
    let feed = feed_rs::parser::Builder::new()
        .id_generator(|links, title, uri| {
            // The library would make up another id at every fetch. Without one, the
            // headline tells stories apart.
            if links.is_empty() {
                String::new()
            } else {
                feed_rs::parser::generate_id(links, title, uri)
            }
        })
        .build()
        .parse(body)
        .map_err(|_| content("The answer is not an RSS or Atom feed"))?;
    let source = feed.title.map(|title| headline(&title.content));
    let received = feed.entries.len();
    let stories = feed
        .entries
        .into_iter()
        .filter_map(|entry| from_entry(entry, source.clone()))
        .collect();
    Ok((received, stories))
}

fn from_entry(entry: Entry, source: Option<String>) -> Option<Story> {
    let text = |text: Option<Text>| text.map(|text| text.content);
    // Short posts often have no title
    let headline = text(entry.title)
        .map(|title| headline(&title))
        .filter(|title| !title.is_empty())
        .or_else(|| text(entry.summary).map(|summary| headline(&without_markup(&summary))))
        .filter(|title| !title.is_empty())?;
    let link = entry
        .links
        .iter()
        .find(|link| link.rel.as_deref().is_none_or(|rel| rel == "alternate"))
        .or(entry.links.first());
    Some(Story {
        id: entry.id,
        headline,
        source,
        url: link.and_then(|link| web_url(&link.href)),
        tags: entry
            .categories
            .iter()
            .map(|category| clean_text(&category.term))
            .filter(|tag| !tag.is_empty())
            .collect(),
        published_at: entry
            .published
            .or(entry.updated)
            .and_then(|date| DateTime::from_timestamp(date.timestamp().as_second(), 0)),
        ..Story::default()
    })
}

fn from_json(body: &[u8], mapping: &Mapping) -> Result<(usize, Vec<Story>), ConnectorError> {
    // Commands may print one story per line, and MCP servers send one per block
    let mut values: Vec<Value> = serde_json::Deserializer::from_slice(body)
        .into_iter()
        .collect::<Result<_, _>>()
        .map_err(|_| content("The answer is neither a feed nor JSON"))?;
    let whole = match values.len() {
        1 => values.remove(0),
        _ => Value::Array(values),
    };
    let items = find_list(&whole, mapping.items.as_deref())?;
    // A JSON Feed names itself once for all its stories
    let source = text(&whole, None, &["title"]).filter(|_| whole.get("version").is_some());
    let stories = items
        .iter()
        .filter_map(|item| from_object(item, &mapping.fields, source.clone()))
        .collect();
    Ok((items.len(), stories))
}

fn find_list<'a>(whole: &'a Value, path: Option<&str>) -> Result<&'a [Value], ConnectorError> {
    if let Some(path) = path {
        return at(whole, path)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .ok_or_else(|| content(format!("There is no list at `{path}`")));
    }
    whole
        .as_array()
        .or_else(|| LISTS.iter().find_map(|key| whole.get(key)?.as_array()))
        .map(Vec::as_slice)
        .or_else(|| text(whole, None, TITLES).map(|_| std::slice::from_ref(whole)))
        .ok_or_else(|| content("No list of stories found. Set `items` to its path"))
}

fn from_object(item: &Value, fields: &Fields, source: Option<String>) -> Option<Story> {
    let headline = headline(&text(item, fields.title.as_deref(), TITLES)?);
    if headline.is_empty() {
        return None;
    }
    Some(Story {
        id: find(item, fields.id.as_deref(), IDS, |id| match id {
            Value::String(id) => Some(id.clone()),
            Value::Number(id) => Some(id.to_string()),
            _ => None,
        })
        .unwrap_or_default(),
        headline,
        source: text(item, fields.source.as_deref(), SOURCES)
            .map(|source| clean_text(&source))
            .or(source),
        url: find(item, fields.url.as_deref(), URLS, |url| {
            web_url(url.as_str()?)
        }),
        location: None,
        tags: find(item, fields.tags.as_deref(), TAGS, tags).unwrap_or_default(),
        score: find(item, fields.score.as_deref(), SCORES, count),
        comments: find(item, fields.comments.as_deref(), COMMENTS, count),
        published_at: find(item, fields.published.as_deref(), DATES, date),
    })
}

/// Look up a key, or a JSON Pointer if it starts with a slash
fn at<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
    if path.starts_with('/') {
        value.pointer(path)
    } else {
        value.get(path)
    }
}

/// Read the value at `path`, or else the first usable one of the common names
fn find<T>(
    item: &Value,
    path: Option<&str>,
    names: &[&str],
    read: impl Fn(&Value) -> Option<T>,
) -> Option<T> {
    match path {
        Some(path) => read(at(item, path)?),
        None => names.iter().find_map(|name| read(item.get(name)?)),
    }
}

fn text(item: &Value, path: Option<&str>, names: &[&str]) -> Option<String> {
    find(item, path, names, |value| value.as_str().map(String::from))
}

/// Read a count written as a number or as text
fn count(value: &Value) -> Option<u32> {
    let number = match value {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse().ok()?,
        _ => return None,
    };
    // The cast keeps to the range of u32
    number.is_finite().then_some(number as u32)
}

fn tags(value: &Value) -> Option<Vec<String>> {
    let tags: Vec<String> = match value {
        Value::Array(tags) => tags
            .iter()
            .filter_map(|tag| tag.as_str().or_else(|| tag.get("name")?.as_str()))
            .map(clean_text)
            .collect(),
        Value::String(tags) => tags.split(',').map(clean_text).collect(),
        _ => return None,
    };
    Some(tags.into_iter().filter(|tag| !tag.is_empty()).collect())
}

/// Read a date written as text or as seconds or milliseconds since 1970
fn date(value: &Value) -> Option<DateTime<Utc>> {
    let text = match value {
        Value::Number(number) => {
            let number = number.as_f64()?;
            let milliseconds = if number.abs() < FIRST_MILLISECONDS {
                number * 1000.0
            } else {
                number
            };
            return DateTime::from_timestamp_millis(milliseconds as i64);
        }
        Value::String(text) => text.trim(),
        _ => return None,
    };
    DateTime::parse_from_rfc3339(text)
        .or_else(|_| DateTime::parse_from_rfc2822(text))
        .map(|date| date.to_utc())
        .ok()
        .or_else(|| {
            // Without a time zone, UTC is the best guess
            ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"]
                .iter()
                .find_map(|format| NaiveDateTime::parse_from_str(text, format).ok())
                .or_else(|| {
                    let date = NaiveDate::parse_from_str(text, "%Y-%m-%d").ok()?;
                    Some(date.and_time(NaiveTime::MIN))
                })
                .map(|date| date.and_utc())
        })
}

fn web_url(url: &str) -> Option<String> {
    let url = url.trim();
    ["https://", "http://"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
        .then(|| url.to_string())
}

/// Longer names are not decoded
const MAX_ENTITY_CHARS: usize = 12;

/// Titles are often HTML that was escaped for its container, so `&amp;` can remain
fn headline(text: &str) -> String {
    let mut plain = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        plain.push_str(before);
        // Looking further would read the rest of the text again for every ampersand
        let end = after
            .char_indices()
            .take(MAX_ENTITY_CHARS)
            .find(|(_, c)| *c == ';');
        let decoded = end.and_then(|(end, _)| Some((entity(&after[..end])?, &after[end + 1..])));
        let (character, next) = decoded.unwrap_or(('&', after));
        plain.push(character);
        rest = next;
    }
    plain.push_str(rest);
    clean_text(&plain)
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)?
        }
    })
}

fn without_markup(html: &str) -> String {
    let mut plain = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                plain.push(' ');
            }
            c if !in_tag => plain.push(c),
            _ => {}
        }
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> Result<Vec<Story>, String> {
        stories(body.as_bytes(), &Mapping::default(), 10).map_err(|e| e.to_string())
    }

    /// Parsing cannot be interrupted, so the fetch deadline would not help
    #[test]
    fn a_huge_title_full_of_ampersands_is_read_quickly() {
        let start = std::time::Instant::now();
        assert!(headline(&"&".repeat(100_000)).starts_with("&&&"));
        assert!(headline(&"&a".repeat(50_000)).starts_with("&a&a"));
        assert!(start.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(
            headline("AT&T; R&D é&é; &amp; &#x1F600;"),
            "AT&T; R&D é&é; & 😀"
        );
    }

    #[test]
    fn rss_and_atom_are_read() {
        let rss = parse(
            r#"<?xml version="1.0"?><rss version="2.0"><channel><title>LWN &amp;amp; more</title>
            <item><title>Tom &amp;amp; Jerry&amp;#39;s &amp;lt;b&amp;gt; tag</title>
              <link>https://lwn.net/1</link><guid>lwn-1</guid>
              <pubDate>Mon, 28 Dec 2026 10:00:00 +0100</pubDate>
              <category>kernel</category></item>
            <item><description>&lt;p&gt;Untitled &lt;b&gt;post&lt;/b&gt;&lt;/p&gt;</description>
              <link>javascript:alert(1)</link></item>
            </channel></rss>"#,
        )
        .unwrap();
        assert_eq!(rss[0].headline, "Tom & Jerry's <b> tag");
        assert_eq!(rss[0].id, "lwn-1");
        assert_eq!(rss[0].source.as_deref(), Some("LWN & more"));
        assert_eq!(rss[0].url.as_deref(), Some("https://lwn.net/1"));
        assert_eq!(rss[0].tags, ["kernel"]);
        assert_eq!(
            rss[0].published_at.unwrap().to_rfc3339(),
            "2026-12-28T09:00:00+00:00"
        );
        assert_eq!(
            rss[1].headline.split_whitespace().collect::<Vec<_>>(),
            ["Untitled", "post"]
        );
        assert_eq!(rss[1].url, None);

        let atom = parse(
            r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Blog</title><id>b</id>
            <updated>2026-12-28T00:00:00Z</updated>
            <entry><id>e1</id><title>Entry</title><updated>2026-12-28T01:00:00Z</updated>
              <link rel="self" href="https://a.example/self"/>
              <link rel="alternate" href="https://a.example/e1"/></entry></feed>"#,
        )
        .unwrap();
        assert_eq!(atom[0].url.as_deref(), Some("https://a.example/e1"));
        assert!(atom[0].published_at.is_some());
    }

    #[test]
    fn json_feed_is_read() {
        let stories = parse(
            r#"{"version": "https://jsonfeed.org/version/1.1", "title": "Notes", "items": [
                {"id": "1", "url": "https://a.example/1", "content_text": "No title here",
                 "date_published": "2026-12-28T10:00:00-05:00", "tags": ["a", ""]}]}"#,
        )
        .unwrap();
        assert_eq!(
            stories,
            [Story {
                id: "1".to_string(),
                headline: "No title here".to_string(),
                source: Some("Notes".to_string()),
                url: Some("https://a.example/1".to_string()),
                tags: vec!["a".to_string()],
                published_at: DateTime::from_timestamp(1798470000, 0),
                ..Story::default()
            }]
        );
    }

    #[test]
    fn common_json_shapes_need_no_mapping() {
        for body in [
            r#"[{"title": "T", "points": 5, "num_comments": "7"}]"#,
            r#"{"result": [{"name": "T", "score": 5.0, "comments": 7}]}"#,
            r#"{"title": "T", "ups": 5, "descendants": 7}"#,
            "\u{feff} {\"title\": \"T\", \"votes\": 5, \"comment_count\": 7}\n",
        ] {
            let stories = parse(body).unwrap();
            assert_eq!(stories.len(), 1, "{body}");
            assert_eq!(stories[0].headline, "T");
            assert_eq!((stories[0].score, stories[0].comments), (Some(5), Some(7)));
        }
        let lines = parse("{\"title\": \"A\"}\n{\"title\": \"B\"}\n").unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(parse("[]"), Ok(vec![]));
    }

    #[test]
    fn other_json_is_read_through_a_mapping() {
        let body = r#"{"data": {"children": [
            {"data": {"title": "Post", "permalink": "https://a.example/p", "ups": 12,
                      "created_utc": 1798470000.0, "link_flair": "news, tech"}}]}}"#;
        let fields = toml::toml! {
            title = "/data/title"
            url = "/data/permalink"
            score = "/data/ups"
            published = "/data/created_utc"
            tags = "/data/link_flair"
        };
        let mapping = |items: &str| Mapping {
            items: Some(items.to_string()),
            fields: fields.clone().try_into().unwrap(),
        };
        let found = stories(body.as_bytes(), &mapping("/data/children"), 10).unwrap();
        assert_eq!(found[0].headline, "Post");
        assert_eq!(found[0].score, Some(12));
        assert_eq!(found[0].tags, ["news", "tech"]);
        assert_eq!(
            found[0].published_at,
            DateTime::from_timestamp(1798470000, 0)
        );

        let error = stories(body.as_bytes(), &mapping("children"), 10).unwrap_err();
        assert_eq!(error.to_string(), "There is no list at `children`");
    }

    #[test]
    fn dates_come_in_many_forms() {
        let expected = DateTime::from_timestamp(1798470000, 0);
        for text in [
            "1798470000",
            "1798470000000",
            r#""2026-12-28T15:00:00Z""#,
            r#""Mon, 28 Dec 2026 10:00:00 -0500""#,
            r#""2026-12-28 15:00:00""#,
        ] {
            assert_eq!(
                date(&serde_json::from_str(text).unwrap()),
                expected,
                "{text}"
            );
        }
        assert!(date(&Value::from("2026-12-28")).is_some());
        assert_eq!(date(&Value::from("yesterday")), None);
    }

    #[test]
    fn strange_numbers_do_not_matter() {
        for (number, expected) in [("-5", 0), ("1e30", u32::MAX), ("2.9", 2)] {
            assert_eq!(
                count(&serde_json::from_str(number).unwrap()),
                Some(expected)
            );
        }
        assert_eq!(count(&Value::from("NaN")), None);
        assert_eq!(date(&serde_json::from_str("1e300").unwrap()), None);
    }

    #[test]
    fn answers_without_stories_are_explained() {
        for (body, message) in [
            ("", "The answer is empty"),
            ("<!DOCTYPE HTML><p>Log in", "This is a web page, not a feed"),
            ("<note/>", "The answer is not an RSS or Atom feed"),
            ("Usage: top", "The answer is neither a feed nor JSON"),
            (
                "{\"ok\": true}",
                "No list of stories found. Set `items` to its path",
            ),
            ("[{\"x\": 1}, 2]", "None of the 2 entries has a title"),
        ] {
            assert_eq!(parse(body), Err(message.to_string()), "{body}");
        }
    }

    #[test]
    fn text_is_made_safe_and_the_limit_applies() {
        let body = r#"[{"title": "a&#27;[2Jb & c &unknown; d", "tags": ["x\u001b"]},
                       {"title": "second"}]"#;
        let stories = stories(body.as_bytes(), &Mapping::default(), 1).unwrap();
        assert_eq!(stories.len(), 1);
        assert_eq!(stories[0].headline, "a [2Jb & c &unknown; d");
        assert_eq!(stories[0].tags, ["x"]);
    }

    #[test]
    fn an_entry_with_neither_id_nor_link_is_the_same_at_every_fetch() {
        let feed = "<rss version='2.0'><channel><title>S</title>\
            <item><title>One</title></item><item><title>Two</title></item></channel></rss>";
        let ids = || -> Vec<String> { parse(feed).unwrap().into_iter().map(|s| s.id).collect() };
        assert_eq!(ids().len(), 2);
        assert_eq!(ids(), ids());
    }
}
