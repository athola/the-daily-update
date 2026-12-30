//! Finding stories in whatever a source sends: RSS, Atom, JSON Feed or other JSON

use data::models::{clean_text, Story};
use feed_rs::model::{Entry, Text};
use jiff::{civil, fmt::rfc2822, tz::TimeZone, Timestamp, ZonedDateTime};
use serde::Deserialize;
use serde_json::Value;

use crate::{short_text, ConnectorError, Fetched};

/// Where JSON that is not a JSON Feed keeps its stories. Each path is a key, or a JSON
/// Pointer such as `/data/children` if it starts with a slash. What is left out is looked
/// for under common names.
#[derive(Default)]
pub(crate) struct Mapping {
    /// The list of stories
    pub items: Option<String>,
    pub fields: Fields,
    /// The web address that is read. Links can be relative to it.
    pub address: Option<String>,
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

impl Fields {
    /// Say which paths lead nowhere. One entry that has the field is enough, as fields can
    /// be optional.
    fn unmatched(&self, items: &[&Value]) -> Option<String> {
        let paths = [
            ("title", &self.title),
            ("url", &self.url),
            ("id", &self.id),
            ("source", &self.source),
            ("score", &self.score),
            ("comments", &self.comments),
            ("published", &self.published),
            ("tags", &self.tags),
        ];
        let problems: Vec<String> = paths
            .iter()
            .filter_map(|(name, path)| Some((name, path.as_deref()?)))
            .filter(|(_, path)| items.iter().all(|item| at(item, path).is_none()))
            .map(|(name, path)| format!("`fields.{name}`: nothing at `{path}`"))
            .collect();
        (!items.is_empty() && !problems.is_empty())
            .then(|| format!("{} in any of {} entries", problems.join(", "), items.len()))
    }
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

/// Text with a smaller number is not a time but, for example, a year
const FIRST_SECONDS_AS_TEXT: f64 = 100_000_000.0;

/// Seconds since 1970 stay below this for thousands of years, and milliseconds are above
const FIRST_MILLISECONDS: f64 = 100_000_000_000.0;

/// What a source sent
struct Received {
    entries: usize,
    /// The entries that have a title
    stories: Vec<Story>,
    problem: Option<String>,
    unreadable_dates: usize,
}

/// Read up to `limit` stories
pub(crate) fn stories(
    body: &[u8],
    mapping: &Mapping,
    limit: usize,
) -> Result<Fetched, ConnectorError> {
    let body = body.strip_prefix("\u{feff}".as_bytes()).unwrap_or(body);
    let body = body.trim_ascii_start();
    let received = match body.first() {
        None => return Err(content("The answer is empty")),
        Some(b'<') => from_xml(body, mapping)?,
        Some(_) => from_json(body, mapping)?,
    };
    let (entries, mut stories) = (received.entries, received.stories);
    if stories.is_empty() && entries > 0 {
        return Err(content(format!(
            "None of the {entries} entries has a title"
        )));
    }
    let mut notes = Vec::new();
    if stories.len() < entries {
        let skipped = entries - stories.len();
        notes.push(format!(
            "Skipped {skipped} of {entries} entries without a title"
        ));
    }
    if received.unreadable_dates > 0 {
        let dates = received.unreadable_dates;
        notes.push(format!("Could not read the dates of {dates} entries"));
    }
    stories.truncate(limit);
    Ok(Fetched {
        stories,
        problem: received.problem,
        notes,
    })
}

fn content(message: impl Into<String>) -> ConnectorError {
    ConnectorError::Content(message.into())
}

fn from_xml(body: &[u8], mapping: &Mapping) -> Result<Received, ConnectorError> {
    let start = body[..body.len().min(15)].to_ascii_lowercase();
    if start.starts_with(b"<!doctype html") || start.starts_with(b"<html") {
        return Err(content("This is a web page, not a feed"));
    }
    let feed = feed_rs::parser::Builder::new()
        .base_uri(mapping.address.as_deref())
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
    let source = feed.title.map(|title| title_text(&title));
    Ok(Received {
        entries: feed.entries.len(),
        stories: feed
            .entries
            .into_iter()
            .filter_map(|entry| from_entry(entry, source.clone()))
            .collect(),
        problem: None,
        unreadable_dates: 0,
    })
}

/// A title in Atom can be HTML. In RSS nothing says so, and `<b>` can be meant as written.
fn title_text(title: &Text) -> String {
    if title.content_type.as_str() == "text/plain" {
        headline(&title.content)
    } else {
        headline(&without_markup(&title.content))
    }
}

fn from_entry(entry: Entry, source: Option<String>) -> Option<Story> {
    let summary = || Some(headline(&without_markup(&entry.summary.as_ref()?.content)));
    // Short posts often have no title
    let headline = entry
        .title
        .as_ref()
        .map(title_text)
        .filter(|title| !title.is_empty())
        .or_else(summary)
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
            .map(|category| category.term.clone())
            .collect(),
        published_at: entry
            .published
            .or(entry.updated)
            .map(|date| date.timestamp()),
        ..Story::default()
    })
}

fn from_json(body: &[u8], mapping: &Mapping) -> Result<Received, ConnectorError> {
    // Commands may print one story per line, and MCP servers send one value per block
    let values: Vec<Value> = serde_json::Deserializer::from_slice(body)
        .into_iter()
        .collect::<Result<_, _>>()
        .map_err(|_| content("The answer is neither a feed nor JSON"))?;
    let (path, fields) = (mapping.items.as_deref(), &mapping.fields);
    let mut items: Vec<&Value> = Vec::new();
    for value in &values {
        if let Some(message) = reported_error(value) {
            // Like an error page, it can repeat the address
            let message = message.filter(|_| mapping.address.is_none());
            return Err(ConnectorError::Refused(match message {
                Some(message) => format!("The source reports an error: {message}"),
                None => "The source reports an error".to_string(),
            }));
        }
        let one_of_many = values.len() > 1 && path.is_none();
        if one_of_many && title(value, fields).is_some() {
            items.push(value);
            continue;
        }
        match find_list(value, path, fields) {
            Ok(list) => items.extend(list),
            Err(_) if one_of_many => items.push(value),
            Err(e) => return Err(e),
        }
    }
    // A JSON Feed names itself once for all its stories
    let source = match values.as_slice() {
        [feed] if feed.get("version").is_some() => text(feed, None, &["title"]),
        _ => None,
    };
    let mut stories = Vec::new();
    let mut unreadable_dates = 0;
    for item in &items {
        let Some(story) = from_object(item, fields, source.clone()) else {
            continue;
        };
        let is_set = |date: &Value| (!date.is_null()).then_some(());
        if story.published_at.is_none()
            && find(item, fields.published.as_deref(), DATES, is_set).is_some()
        {
            unreadable_dates += 1;
        }
        stories.push(story);
    }
    Ok(Received {
        entries: items.len(),
        stories,
        problem: fields.unmatched(&items),
        unreadable_dates,
    })
}

/// Some sources report an error with a status of success. Gives the message, if there is one.
fn reported_error(answer: &Value) -> Option<Option<String>> {
    const MESSAGES: &[&str] = &["message", "detail", "description", "text", "title"];
    let is_set = |value: &&Value| match value {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(list) => !list.is_empty(),
        Value::Object(object) => !object.is_empty(),
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::Bool(true) => true,
    };
    let error = ["error", "errors"]
        .iter()
        .filter_map(|key| answer.get(key))
        .find(is_set);
    if error.is_none() && answer.get("status").and_then(Value::as_str) != Some("error") {
        return None;
    }
    let message = error
        .map(|error| error.get(0).unwrap_or(error))
        .and_then(|error| match error {
            Value::String(message) => Some(message.clone()),
            error => text(error, None, MESSAGES),
        })
        .or_else(|| text(answer, None, MESSAGES));
    Some(message.map(|message| short_text(&message)))
}

fn find_list<'a>(
    whole: &'a Value,
    path: Option<&str>,
    fields: &Fields,
) -> Result<&'a [Value], ConnectorError> {
    if let Some(path) = path {
        return at(whole, path)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .ok_or_else(|| content(format!("There is no list at `{path}`")));
    }
    let list = whole
        .as_array()
        .or_else(|| LISTS.iter().find_map(|key| whole.get(key)?.as_array()));
    if let Some(list) = list {
        return Ok(list);
    }
    // Any message has a title or a text, so a story alone needs more than that
    match from_object(whole, fields, None) {
        Some(story) if story.url.is_some() || !story.id.is_empty() => {
            Ok(std::slice::from_ref(whole))
        }
        Some(_) => Err(content(
            "No list of stories found. A single story needs a link or an id",
        )),
        None => Err(content("No list of stories found. Set `items` to its path")),
    }
}

/// The title of an entry or, as short posts often have none, the start of its text
fn title(item: &Value, fields: &Fields) -> Option<String> {
    let path = fields.title.as_deref();
    let plain = |text: &Value| Some(headline(text.as_str()?)).filter(|text| !text.is_empty());
    let html = |text: &Value| plain(&Value::from(without_markup(text.as_str()?)));
    find(item, path, TITLES, plain).or_else(|| match path {
        None => html(item.get("content_html")?),
        Some(_) => None,
    })
}

fn from_object(item: &Value, fields: &Fields, source: Option<String>) -> Option<Story> {
    Some(Story {
        id: find(item, fields.id.as_deref(), IDS, |id| match id {
            Value::String(id) => Some(id.clone()),
            Value::Number(id) => Some(id.to_string()),
            _ => None,
        })
        .unwrap_or_default(),
        headline: title(item, fields)?,
        source: text(item, fields.source.as_deref(), SOURCES).or(source),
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
    match value {
        Value::Array(tags) => {
            let name = |tag: &Value| {
                let name = tag.as_str().or_else(|| tag.get("name")?.as_str());
                name.map(String::from)
            };
            Some(tags.iter().filter_map(name).collect())
        }
        Value::String(tags) => Some(tags.split(',').map(String::from).collect()),
        _ => None,
    }
}

const UNPADDED_FORMATS: [&str; 3] = ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d"];

/// Read a date written as text or as seconds or milliseconds since 1970
fn date(value: &Value) -> Option<Timestamp> {
    let text = match value {
        Value::Number(number) => return unix_time(number.as_f64()?),
        Value::String(text) => text.trim(),
        _ => return None,
    };
    if let Ok(number) = text.parse::<f64>() {
        return unix_time(number).filter(|_| number >= FIRST_SECONDS_AS_TEXT);
    }
    // A zone's name that is not known counts as no time zone, and without one UTC is the
    // best guess
    text.parse()
        .or_else(|_| text.parse::<ZonedDateTime>().map(|date| date.timestamp()))
        .or_else(|_| rfc2822::DateTimeParser::new().parse_timestamp(text))
        .or_else(|_| {
            let date = text.parse::<civil::DateTime>();
            // For months, days and hours of one digit
            let date = UNPADDED_FORMATS.iter().fold(date, |date, format| {
                date.or_else(|_| civil::DateTime::strptime(format, text))
            });
            TimeZone::UTC.to_timestamp(date?)
        })
        .ok()
}

fn unix_time(number: f64) -> Option<Timestamp> {
    let milliseconds = if number.abs() < FIRST_MILLISECONDS {
        number * 1000.0
    } else {
        number
    };
    Timestamp::from_millisecond(milliseconds as i64).ok()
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

/// Tags that can stand within a word
const INLINE_TAGS: &[&str] = &[
    "a", "abbr", "b", "code", "em", "i", "mark", "s", "small", "span", "strong", "sub", "sup", "u",
];

fn without_markup(html: &str) -> String {
    let mut plain = String::new();
    let mut rest = html;
    while let Some((before, after)) = rest.split_once('<') {
        plain.push_str(before);
        let is_tag = after.starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c));
        if !is_tag {
            plain.push('<');
            rest = after;
            continue;
        }
        let (tag, next) = after.split_once('>').unwrap_or((after, ""));
        let name = tag.trim_start_matches('/');
        let name = name.split(|c: char| !c.is_ascii_alphanumeric()).next();
        if !name.is_some_and(|name| INLINE_TAGS.contains(&name.to_ascii_lowercase().as_str())) {
            plain.push(' ');
        }
        rest = next;
    }
    plain.push_str(rest);
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> Result<Vec<Story>, String> {
        fetch(body, &Mapping::default()).map(|fetched| fetched.stories)
    }

    fn fetch(body: &str, mapping: &Mapping) -> Result<Fetched, String> {
        stories(body.as_bytes(), mapping, 10).map_err(|e| e.to_string())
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
            rss[0].published_at.unwrap().to_string(),
            "2026-12-28T09:00:00Z"
        );
        assert_eq!(rss[1].headline, "Untitled post");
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
    fn atom_titles_can_be_html_and_links_relative() {
        let mapping = Mapping {
            address: Some("https://a.example/blog/atom.xml".to_string()),
            ..Mapping::default()
        };
        let body = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Blog</title><id>b</id>
            <updated>2026-12-28T00:00:00Z</updated>
            <entry><id>e1</id><title type="html">R&amp;amp;D: H&lt;sub&gt;2&lt;/sub&gt;O if a &lt; b</title>
              <updated>2026-12-28T01:00:00Z</updated><link href="posts/1"/></entry>
            <entry><id>e2</id><title>Two</title><updated>2026-12-28T01:00:00Z</updated>
              <link href="javascript:alert(1)"/></entry></feed>"#;
        let stories = fetch(body, &mapping).unwrap().stories;
        assert_eq!(stories[0].headline, "R&D: H2O if a < b");
        assert_eq!(
            stories[0].url.as_deref(),
            Some("https://a.example/blog/posts/1")
        );
        assert_eq!(stories[1].url, None);
    }

    #[test]
    fn json_feed_is_read() {
        let stories = parse(
            r#"{"version": "https://jsonfeed.org/version/1.1", "title": "Notes", "items": [
                {"id": "1", "url": "https://a.example/1", "content_text": "No title here",
                 "date_published": "2026-12-28T10:00:00-05:00", "tags": ["a"]}]}"#,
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
                published_at: Timestamp::from_second(1798470000).ok(),
                ..Story::default()
            }]
        );
    }

    #[test]
    fn an_entry_without_a_title_is_known_by_its_text() {
        let stories = parse(
            r#"{"version": "https://jsonfeed.org/version/1.1", "items": [
                {"id": "1", "content_html": "<p>Only <b>HTML</b></p>"},
                {"id": "2", "title": "", "content_text": "Empty title"}]}"#,
        )
        .unwrap();
        assert_eq!(stories[0].headline, "Only HTML");
        assert_eq!(stories[1].headline, "Empty title");
    }

    #[test]
    fn common_json_shapes_need_no_mapping() {
        for body in [
            r#"[{"title": "T", "points": 5, "num_comments": "7"}]"#,
            r#"{"result": [{"name": "T", "score": 5.0, "comments": 7}]}"#,
            r#"{"id": 1, "title": "T", "ups": 5, "descendants": 7}"#,
            "\u{feff} [{\"title\": \"T\", \"votes\": 5, \"comment_count\": 7}]\n",
        ] {
            let stories = parse(body).unwrap();
            assert_eq!(stories.len(), 1, "{body}");
            assert_eq!(stories[0].headline, "T");
            assert_eq!((stories[0].score, stories[0].comments), (Some(5), Some(7)));
        }
        let lines = parse("{\"title\": \"A\"}\n{\"title\": \"B\"}\n").unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(parse("[]"), Ok(vec![]));

        // An MCP server can send several lists
        let lists = parse(r#"[{"title": "A"}] {"items": [{"title": "B"}, {"title": "C"}]}"#);
        assert_eq!(lists.unwrap().len(), 3);
    }

    #[test]
    fn a_path_that_leads_nowhere_is_reported() {
        let body = r#"[{"title": "A", "pts": 1, "tags": null}, {"title": "B", "when": "soon"}]"#;
        let fields = toml::toml! {
            url = "/links/0"
            score = "pts"
            comments = "talk"
            published = "when"
            tags = "tags"
        };
        let mapping = Mapping {
            fields: fields.try_into().unwrap(),
            ..Mapping::default()
        };
        let fetched = fetch(body, &mapping).unwrap();
        assert_eq!(fetched.stories.len(), 2);
        assert_eq!(
            fetched.problem.as_deref(),
            Some(
                "`fields.url`: nothing at `/links/0`, `fields.comments`: nothing at `talk` \
                 in any of 2 entries"
            )
        );
        assert_eq!(fetched.notes, ["Could not read the dates of 1 entries"]);
        assert_eq!(fetch("[]", &mapping), Ok(Fetched::default()));
    }

    #[test]
    fn an_error_reported_with_success_is_not_a_story() {
        let error = "The source reports an error";
        for (body, message) in [
            (
                r#"{"status": "error", "text": "Invalid token"}"#,
                ": Invalid token",
            ),
            (
                r#"{"error": "token expired", "items": []}"#,
                ": token expired",
            ),
            (r#"{"errors": [{"message": "no"}], "data": []}"#, ": no"),
            (r#"{"error": {"code": 5}}"#, ""),
        ] {
            assert_eq!(parse(body), Err(format!("{error}{message}")), "{body}");
            // Like an error page, the message can repeat the address
            let mapping = Mapping {
                address: Some("https://a.example/SECRET".to_string()),
                ..Mapping::default()
            };
            assert_eq!(fetch(body, &mapping), Err(error.to_string()), "{body}");
        }
        let fine = r#"{"error": null, "errors": [], "items": [{"title": "T"}]}"#;
        assert_eq!(parse(fine).unwrap().len(), 1);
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
            ..Mapping::default()
        };
        let fetched = fetch(body, &mapping("/data/children")).unwrap();
        assert_eq!(fetched.problem, None);
        let found = fetched.stories;
        assert_eq!(found[0].headline, "Post");
        assert_eq!(found[0].score, Some(12));
        assert_eq!(found[0].tags, ["news", " tech"]);
        assert_eq!(
            found[0].published_at,
            Timestamp::from_second(1798470000).ok()
        );

        let error = fetch(body, &mapping("children")).unwrap_err();
        assert_eq!(error, "There is no list at `children`");
    }

    #[test]
    fn dates_come_in_many_forms() {
        let expected = Timestamp::from_second(1798470000).ok();
        for text in [
            "1798470000",
            "1798470000000",
            r#""1798470000""#,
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
        for text in ["2026-1-5", "2026-01-05"] {
            let midnight = "2026-01-05T00:00:00Z".parse().ok();
            assert_eq!(date(&Value::from(text)), midnight, "{text}");
        }
        for (text, expected) in [
            ("2026-1-5 3:04:05", "2026-01-05T03:04:05Z"),
            ("2026-1-5T3:04:05", "2026-01-05T03:04:05Z"),
            ("2026-1-5 3:04:05.25", "2026-01-05T03:04:05.25Z"),
            ("2026-12-28 9:03:04", "2026-12-28T09:03:04Z"),
            (
                "2026-12-28T10:00:00-05:00[America/New_York]",
                "2026-12-28T15:00:00Z",
            ),
            (
                "2026-12-28T10:00:00[America/New_York]",
                "2026-12-28T15:00:00Z",
            ),
            ("2026-12-28T10:00:00[-05:00]", "2026-12-28T15:00:00Z"),
            ("Mon, 28 Dec 2026 15:00:00 EST", "2026-12-28T20:00:00Z"),
            // Not among the names that mail and RSS define
            ("Mon, 28 Dec 2026 15:00:00 CET", "2026-12-28T15:00:00Z"),
        ] {
            let expected = expected.parse().ok();
            assert_eq!(date(&Value::from(text)), expected, "{text}");
        }
        for text in ["yesterday", "2026", "20261228", "NaN"] {
            assert_eq!(date(&Value::from(text)), None, "{text}");
        }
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
            (
                r#"{"message": "Not here", "name": "NotFound"}"#,
                "No list of stories found. A single story needs a link or an id",
            ),
            ("[{\"x\": 1}, 2]", "None of the 2 entries has a title"),
        ] {
            assert_eq!(parse(body), Err(message.to_string()), "{body}");
        }
    }

    #[test]
    fn text_is_made_safe_and_the_limit_applies() {
        let body = r#"[{"title": "a&#27;[2Jb & c &unknown; d"}, {"x": 1}, {"title": "second"}]"#;
        let fetched = stories(body.as_bytes(), &Mapping::default(), 1).unwrap();
        assert_eq!(fetched.stories.len(), 1);
        assert_eq!(fetched.stories[0].headline, "a [2Jb & c &unknown; d");
        assert_eq!(fetched.notes, ["Skipped 1 of 3 entries without a title"]);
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
