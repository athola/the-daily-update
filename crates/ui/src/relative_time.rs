//! Relative timestamps for display

use jiff::{SignedDuration, Timestamp};

/// Format relative time for display
pub(crate) fn format_relative_time(dt: Timestamp) -> String {
    in_words(short_age(dt))
}

fn in_words(short: String) -> String {
    match short.as_str() {
        "now" => "just now".to_string(),
        _ => format!("{short} ago"),
    }
}

/// For a narrow column: four cells at most, until something is a thousand years old
pub(crate) fn short_age(dt: Timestamp) -> String {
    shorten(Timestamp::now() - dt)
}

fn shorten(age: SignedDuration) -> String {
    let days = age.as_hours() / 24;
    if age < SignedDuration::from_mins(1) {
        "now".to_string()
    } else if age < SignedDuration::from_hours(1) {
        format!("{}m", age.as_mins())
    } else if days < 1 {
        format!("{}h", age.as_hours())
    } else if days < 365 {
        format!("{days}d")
    } else {
        format!("{}y", days / 365)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_each_unit_and_truncates_at_boundaries() {
        let cases = [
            // The computer's clock can be behind
            (SignedDuration::from_hours(-2), "just now"),
            (SignedDuration::ZERO, "just now"),
            (SignedDuration::from_secs(59), "just now"),
            (SignedDuration::from_mins(1), "1m ago"),
            (SignedDuration::from_mins(59), "59m ago"),
            (SignedDuration::from_hours(1), "1h ago"),
            (SignedDuration::from_mins(90), "1h ago"),
            (SignedDuration::from_hours(23), "23h ago"),
            (SignedDuration::from_hours(24), "1d ago"),
            (SignedDuration::from_hours(47), "1d ago"),
            (SignedDuration::from_hours(24 * 364), "364d ago"),
            (SignedDuration::from_hours(24 * 365), "1y ago"),
            (SignedDuration::from_hours(24 * 365 * 12), "12y ago"),
        ];
        for (age, expected) in cases {
            assert_eq!(in_words(shorten(age)), expected);
        }
    }
}
