use std::fmt;

use hyperidle_domain::dates;
use std::time::{Duration, SystemTime};

const SEARCH_MINUTES: u32 = 400 * 24 * 60;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CronError {
    InvalidExpression(String),
    NoMatch,
}

impl fmt::Display for CronError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidExpression(message) => f.write_str(message),
            Self::NoMatch => f.write_str("No cron match found within 400 days"),
        }
    }
}

impl std::error::Error for CronError {}

/// A decimal number inside the field: digits only.
fn number(text: &str, min: u64, max: u64) -> Option<u64> {
    let digits = text.bytes().all(|b| b.is_ascii_digit());
    let value = text.parse().ok().filter(|_| digits)?;
    (min..=max).contains(&value).then_some(value)
}

fn parse_field(field: &str, min: u64, max: u64, names: &[&str]) -> Result<u64, CronError> {
    if field == "*" {
        return Ok(u64::MAX);
    }

    let mut values = 0;
    for part in field.split(',') {
        let refused =
            |what: &str| CronError::InvalidExpression(format!("Invalid cron {what}: {part}"));
        if let Some(day) = names
            .iter()
            .position(|name| name.eq_ignore_ascii_case(part))
        {
            values |= 1 << day;
        } else if let Some((start, end)) = part.split_once('-') {
            let start = number(start, min, max).ok_or_else(|| refused("range"))?;
            let end = number(end, min, max).ok_or_else(|| refused("range"))?;
            for value in start..=end {
                values |= 1 << value;
            }
        } else if let Some(step) = part.strip_prefix("*/") {
            let step = number(step, 1, max).ok_or_else(|| refused("step"))?;
            for value in (min..=max).step_by(step as usize) {
                values |= 1 << value;
            }
        } else {
            values |= 1 << number(part, min, max).ok_or_else(|| refused("field value"))?;
        }
    }
    Ok(values)
}

pub(crate) fn parse(expression: &str) -> Result<[u64; 5], CronError> {
    let fields: Vec<_> = expression.split_whitespace().collect();
    let [minute, hour, day, month, weekday] = fields.as_slice() else {
        return Err(CronError::InvalidExpression(format!(
            "Invalid cron expression: expected 5 fields, got {}",
            fields.len().max(1)
        )));
    };

    let minute = parse_field(minute, 0, 59, &[])?;
    let hour = parse_field(hour, 0, 23, &[])?;
    let day = parse_field(day, 1, 31, &[])?;
    let month = parse_field(month, 1, 12, &[])?;
    let days = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
    let weekday = parse_field(weekday, 0, 6, &days)?;

    Ok([minute, hour, day, month, weekday])
}

/// Find the first matching UTC minute strictly after `from`.
pub fn next_run(expression: &str, from: SystemTime) -> Result<SystemTime, CronError> {
    let [minute, hour, day, month, weekday] = parse(expression)?;
    let next_minute = (dates::unix_nanos(from).div_euclid(60_000_000_000) + 1) * 60_000_000_000;
    let mut candidate = dates::from_unix_nanos(next_minute);
    for _ in 0..SEARCH_MINUTES {
        let at = dates::utc(candidate);
        // No time of ours is written with a longer year.
        if at.year > 9999 {
            break;
        }
        if month & (1 << at.month) != 0
            && day & (1 << at.day) != 0
            && weekday & (1 << at.weekday) != 0
            && hour & (1 << at.hour) != 0
            && minute & (1 << at.minute) != 0
        {
            return Ok(candidate);
        }
        candidate += Duration::from_secs(60);
    }
    Err(CronError::NoMatch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(year: i64, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> SystemTime {
        utc_nano(year, month, day, hour, minute, second, 0)
    }

    fn utc_nano(
        year: i64,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
        nanosecond: u32,
    ) -> SystemTime {
        dates::from_utc(year, month, day, hour, minute, second, nanosecond).unwrap()
    }

    #[test]
    fn matches_reference_schedules_and_and_semantics() {
        let now = utc(2025, 1, 15, 10, 0, 0);
        assert_eq!(next_run("*/5 * * * *", now), Ok(utc(2025, 1, 15, 10, 5, 0)));
        assert_eq!(next_run("0 9 * * *", now), Ok(utc(2025, 1, 16, 9, 0, 0)));
        assert_eq!(
            next_run("0 10 * * MON", now),
            Ok(utc(2025, 1, 20, 10, 0, 0))
        );
        // Day-of-month and day-of-week combine with AND (not Vixie OR).
        assert_eq!(
            next_run("0 0 13 * FRI", utc(2025, 1, 1, 0, 0, 0)),
            Ok(utc(2025, 6, 13, 0, 0, 0))
        );
        // Step starts at field minimum (day 1 -> 1, 6, 11, ...).
        assert_eq!(
            next_run("0 0 */5 * *", utc(2025, 1, 1, 0, 0, 0)),
            Ok(utc(2025, 1, 6, 0, 0, 0))
        );
    }

    #[test]
    fn names_ranges_lists_and_blanks() {
        let now = utc(2025, 1, 15, 10, 0, 0);
        for (expression, expected) in [
            ("08 * * * *", utc(2025, 1, 15, 10, 8, 0)),
            ("1-3,59 * * * *", utc(2025, 1, 15, 10, 1, 0)),
            ("*/59 * * * *", utc(2025, 1, 15, 10, 59, 0)),
            ("* * * * fri", utc(2025, 1, 17, 0, 0, 0)),
            (
                "\t0\u{00A0}9\n*\r*\u{3000}*\u{2028}",
                utc(2025, 1, 16, 9, 0, 0),
            ),
        ] {
            assert_eq!(next_run(expression, now), Ok(expected), "{expression:?}");
        }
        // A range that runs backwards holds nothing.
        assert_eq!(next_run("5-1 * * * *", now), Err(CronError::NoMatch));
    }

    #[test]
    fn what_is_no_number_of_its_field_is_refused() {
        let huge = "9".repeat(40);
        for (expression, expected) in [
            ("+5 * * * *", "field value: +5"),
            ("5abc * * * *", "field value: 5abc"),
            ("0x10 * * * *", "field value: 0x10"),
            ("1e2 * * * *", "field value: 1e2"),
            ("60 * * * *", "field value: 60"),
            ("* * 0 * *", "field value: 0"),
            ("MON * * * *", "field value: MON"),
            ("* * sun * *", "field value: sun"),
            ("* * * * fr\u{0131}", "field value: fr\u{0131}"),
            ("1-2-3 * * * *", "range: 1-2-3"),
            ("1foo-3bar * * * *", "range: 1foo-3bar"),
            ("1-5/2 * * * *", "range: 1-5/2"),
            ("100-5 * * * *", "range: 100-5"),
            ("5-60 * * * *", "range: 5-60"),
            ("*/+5 * * * *", "step: */+5"),
            ("*/60 * * * *", "step: */60"),
            (&format!("{huge} * * * *"), &format!("field value: {huge}")),
        ] {
            assert_eq!(
                parse(expression).unwrap_err().to_string(),
                format!("Invalid cron {expected}"),
                "{expression:?}"
            );
        }
    }

    #[test]
    fn invalid_expressions_report_matching_errors() {
        let now = utc(2025, 1, 15, 10, 0, 0);
        let cases = [
            ("", "Invalid cron expression: expected 5 fields, got 1"),
            (
                "   \t\n",
                "Invalid cron expression: expected 5 fields, got 1",
            ),
            (
                "* * * *",
                "Invalid cron expression: expected 5 fields, got 4",
            ),
            (
                "not valid cron",
                "Invalid cron expression: expected 5 fields, got 3",
            ),
            (
                "* * * * * *",
                "Invalid cron expression: expected 5 fields, got 6",
            ),
            ("-1 * * * *", "Invalid cron range: -1"),
            ("1--2 * * * *", "Invalid cron range: 1--2"),
            ("*/-1 * * * *", "Invalid cron range: */-1"),
            ("0-5 * 0-5 * *", "Invalid cron range: 0-5"),
            ("* * * * MON-FRI", "Invalid cron range: MON-FRI"),
            ("*/0 * * * *", "Invalid cron step: */0"),
            ("*/+0 * * * *", "Invalid cron step: */+0"),
            ("*/0x10 * * * *", "Invalid cron step: */0x10"),
            ("*/ * * * *", "Invalid cron step: */"),
            ("* * * * 7", "Invalid cron field value: 7"),
            ("*,1 * * * *", "Invalid cron field value: *"),
            ("1, * * * *", "Invalid cron field value: "),
            ("++1 * * * *", "Invalid cron field value: ++1"),
        ];
        for (expr, expected) in cases {
            let err = next_run(expr, now).unwrap_err();
            assert_eq!(err.to_string(), expected, "expression: {expr:?}");
        }
    }

    #[test]
    fn subseconds_and_pre_epoch_timestamps() {
        // Strictly after from, flooring seconds/nanoseconds first.
        assert_eq!(
            next_run("0 10 * * *", utc_nano(2025, 1, 15, 9, 59, 59, 999_999_999)),
            Ok(utc(2025, 1, 15, 10, 0, 0))
        );
        assert_eq!(
            next_run("0 10 * * *", utc_nano(2025, 1, 15, 10, 0, 0, 1)),
            Ok(utc(2025, 1, 16, 10, 0, 0))
        );

        // Pre-1970 negative timestamps with and without subseconds.
        assert_eq!(
            next_run("0 0 1 1 *", utc_nano(1969, 12, 31, 23, 59, 59, 500_000_000)),
            Ok(utc(1970, 1, 1, 0, 0, 0))
        );
        assert_eq!(
            next_run("0 0 1 1 *", utc_nano(1969, 12, 31, 23, 59, 0, 500_000_000)),
            Ok(utc(1970, 1, 1, 0, 0, 0))
        );
        assert_eq!(
            next_run("59 23 31 12 *", utc(1969, 12, 31, 23, 59, 0)),
            Ok(utc(1970, 12, 31, 23, 59, 0))
        );
        assert_eq!(
            next_run(
                "59 23 31 12 *",
                utc_nano(1969, 12, 31, 23, 58, 59, 999_000_000)
            ),
            Ok(utc(1969, 12, 31, 23, 59, 0))
        );
    }

    #[test]
    fn leap_years_and_400_day_cutoff_boundaries() {
        // Leap day match, non-leap skip, century non-leap (2100), 400-year leap (2000).
        assert_eq!(
            next_run("0 0 29 2 *", utc(2024, 2, 28, 23, 59, 0)),
            Ok(utc(2024, 2, 29, 0, 0, 0))
        );
        assert_eq!(
            next_run("0 0 29 2 *", utc(2024, 2, 29, 0, 0, 0)),
            Err(CronError::NoMatch)
        );
        assert_eq!(
            next_run("0 0 * * *", utc(2025, 2, 28, 23, 59, 0)),
            Ok(utc(2025, 3, 1, 0, 0, 0))
        );
        assert_eq!(
            next_run("0 0 * * *", utc(2100, 2, 28, 23, 59, 0)),
            Ok(utc(2100, 3, 1, 0, 0, 0))
        );
        assert_eq!(
            next_run("0 0 29 2 *", utc(2000, 2, 28, 23, 59, 0)),
            Ok(utc(2000, 2, 29, 0, 0, 0))
        );
        assert_eq!(
            next_run("0 0 30 2 *", utc(2025, 1, 1, 0, 0, 0)),
            Err(CronError::NoMatch)
        );
        assert_eq!(
            CronError::NoMatch.to_string(),
            "No cron match found within 400 days"
        );

        // Exact 400-day (576,000 minute) cutoff: inclusive at minute 576,000, excluded at 576,001.
        assert_eq!(
            next_run("0 0 29 2 *", utc(2023, 1, 25, 0, 0, 0)),
            Ok(utc(2024, 2, 29, 0, 0, 0))
        );
        assert_eq!(
            next_run("0 0 29 2 *", utc_nano(2023, 1, 25, 0, 0, 59, 999_000_000)),
            Ok(utc(2024, 2, 29, 0, 0, 0))
        );
        assert_eq!(
            next_run("0 0 29 2 *", utc_nano(2023, 1, 24, 23, 59, 59, 999_000_000)),
            Err(CronError::NoMatch)
        );
        assert_eq!(
            next_run("0 0 5 2 THU", utc(2025, 1, 1, 0, 0, 0)),
            Ok(utc(2026, 2, 5, 0, 0, 0))
        );
        assert_eq!(
            next_run("1 0 5 2 THU", utc(2025, 1, 1, 0, 0, 0)),
            Err(CronError::NoMatch)
        );

        // Upper boundary of four digit years never panics.
        assert_eq!(
            next_run("59 23 31 12 *", utc(9999, 12, 31, 23, 58, 0)),
            Ok(utc(9999, 12, 31, 23, 59, 0))
        );
        assert_eq!(
            next_run("0 0 1 1 *", utc(9999, 12, 31, 23, 58, 0)),
            Err(CronError::NoMatch)
        );
        assert_eq!(
            next_run("* * * * *", utc(9999, 12, 31, 23, 59, 0)),
            Err(CronError::NoMatch)
        );
    }
}
