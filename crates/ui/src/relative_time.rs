//! Relative timestamps for display

use jiff::{SignedDuration, Timestamp};

/// Format relative time for display
pub(crate) fn format_relative_time(dt: Timestamp) -> String {
    format_age(Timestamp::now() - dt)
}

fn format_age(diff: SignedDuration) -> String {
    if diff < SignedDuration::from_mins(1) {
        "just now".to_string()
    } else if diff < SignedDuration::from_hours(1) {
        format!("{}m ago", diff.as_mins())
    } else if diff < SignedDuration::from_hours(24) {
        format!("{}h ago", diff.as_hours())
    } else {
        format!("{}d ago", diff.as_hours() / 24)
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
            (SignedDuration::from_hours(24 * 30), "30d ago"),
        ];
        for (age, expected) in cases {
            assert_eq!(format_age(age), expected);
        }
    }
}
