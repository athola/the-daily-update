//! Recognising one story on several sites by its address

use std::collections::HashMap;

use data::models::NewsItem;

/// Group stories from different connectors that link to the same page, in order of first
/// appearance. One connector's entries stay apart: release notes often share a page.
pub(crate) fn group(items: &[NewsItem]) -> Vec<Vec<&NewsItem>> {
    let mut groups: Vec<Vec<&NewsItem>> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    for item in items {
        let page = item.url.as_deref().and_then(page);
        let index = page.map(|page| *known.entry(page).or_insert(groups.len()));
        match index.and_then(|index| groups.get_mut(index)) {
            Some(group) if group.iter().all(|i| i.connector != item.connector) => group.push(item),
            _ => groups.push(vec![item]),
        }
    }
    groups
}

/// Whether two stories link to the same page
pub fn same_page(a: &NewsItem, b: &NewsItem) -> bool {
    let page = |item: &NewsItem| item.url.as_deref().and_then(page);
    page(a).is_some_and(|a| Some(a) == page(b))
}

/// Reduce an address to the page it names, without the parts that differ between sites.
/// A bare site is not a story.
fn page(url: &str) -> Option<String> {
    let (_, address) = url.split_once("://")?;
    let address = address.split('#').next()?;
    let (location, query) = address.split_once('?').unwrap_or((address, ""));
    let (host, path) = location.split_once('/').unwrap_or((location, ""));
    let host = host.to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let path = path.trim_end_matches('/');

    let tracks = |parameter: &&str| {
        ["utm_", "fbclid=", "gclid=", "ref="]
            .iter()
            .any(|name| parameter.starts_with(name))
    };
    let query: Vec<&str> = query
        .split('&')
        .filter(|parameter| !parameter.is_empty() && !tracks(parameter))
        .collect();
    if path.is_empty() && query.is_empty() {
        return None;
    }
    Some(format!("{host}/{path}?{}", query.join("&")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_one_page_are_equal() {
        let same = [
            "https://example.com/Post",
            "http://www.Example.com/Post/",
            "https://example.com/Post?utm_source=hn&utm_medium=x#top",
        ];
        for url in same {
            assert_eq!(page(url), page(same[0]), "{url}");
        }
        for url in [
            "https://example.com/post",
            "https://example.com/Post?id=2",
            "https://blog.example.com/Post",
        ] {
            assert_ne!(page(url), page(same[0]), "{url}");
        }
        assert_eq!(page("https://example.com/"), None);
        assert_eq!(page("not an address"), None);
    }
}
