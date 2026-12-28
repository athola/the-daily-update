//! Relative timestamps for display

use chrono::{DateTime, Duration, Utc};

/// Format relative time for display
pub(crate) fn format_relative_time(dt: DateTime<Utc>) -> String {
    format_age(Utc::now() - dt)
}

fn format_age(diff: Duration) -> String {
    if diff < Duration::minutes(1) {
        "just now".to_string()
    } else if diff < Duration::hours(1) {
        format!("{}m ago", diff.num_minutes())
    } else if diff < Duration::hours(24) {
        format!("{}h ago", diff.num_hours())
    } else {
        format!("{}d ago", diff.num_days())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_each_unit_and_truncates_at_boundaries() {
        let cases = [
            (Duration::zero(), "just now"),
            (Duration::seconds(59), "just now"),
            (Duration::minutes(1), "1m ago"),
            (Duration::minutes(59), "59m ago"),
            (Duration::hours(1), "1h ago"),
            (Duration::minutes(90), "1h ago"),
            (Duration::hours(23), "23h ago"),
            (Duration::hours(25), "1d ago"),
            (Duration::days(30), "30d ago"),
        ];
        for (age, expected) in cases {
            assert_eq!(format_age(age), expected);
        }
    }
}
