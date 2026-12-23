use std::fmt;

use time::{Duration, OffsetDateTime};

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

fn cron_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | ' '
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
            | '\u{FEFF}'
    )
}

// Match parseInt's decimal prefix. Values above u64 only matter here as
// out-of-range values, empty ranges, or steps larger than the entire field.
fn decimal_prefix(part: &str) -> Option<u64> {
    let part = part.strip_prefix('+').unwrap_or(part);
    let mut digits = part.bytes().take_while(u8::is_ascii_digit);
    let first = u64::from(digits.next()? - b'0');
    Some(digits.fold(first, |value, digit| {
        value
            .saturating_mul(10)
            .saturating_add(u64::from(digit - b'0'))
    }))
}

fn parse_field(field: &str, min: u64, max: u64) -> Result<u64, CronError> {
    if field == "*" {
        return Ok(u64::MAX);
    }

    let mut values = 0;
    for part in field.split(',') {
        // The TypeScript parser accepts day names in every field.
        let day_names = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
        let uppercase = part.to_uppercase();
        if let Some(day) = day_names.iter().position(|name| *name == uppercase) {
            values |= 1 << day;
        } else if let Some((start, rest)) = part.split_once('-') {
            let end = rest.split('-').next().unwrap_or_default();
            let invalid = || CronError::InvalidExpression(format!("Invalid cron range: {part}"));
            let start = decimal_prefix(start)
                .filter(|&value| value >= min)
                .ok_or_else(invalid)?;
            let end = decimal_prefix(end)
                .filter(|&value| value <= max)
                .ok_or_else(invalid)?;
            for value in start..=end {
                values |= 1 << value;
            }
        } else if let Some(step) = part.strip_prefix("*/") {
            let step = decimal_prefix(step)
                .filter(|&value| value > 0)
                .ok_or_else(|| {
                    CronError::InvalidExpression(format!("Invalid cron step: {part}"))
                })?;
            let mut value = min;
            while value <= max {
                values |= 1 << value;
                value = value.saturating_add(step);
            }
        } else {
            let value = decimal_prefix(part)
                .filter(|value| (min..=max).contains(value))
                .ok_or_else(|| {
                    CronError::InvalidExpression(format!("Invalid cron field value: {part}"))
                })?;
            values |= 1 << value;
        }
    }
    Ok(values)
}

pub(crate) fn parse(expression: &str) -> Result<[u64; 5], CronError> {
    let fields: Vec<_> = expression
        .trim_matches(cron_whitespace)
        .split(cron_whitespace)
        .filter(|field| !field.is_empty())
        .collect();
    let [minute, hour, day, month, weekday] = fields.as_slice() else {
        return Err(CronError::InvalidExpression(format!(
            "Invalid cron expression: expected 5 fields, got {}",
            fields.len().max(1)
        )));
    };

    let minute = parse_field(minute, 0, 59)?;
    let hour = parse_field(hour, 0, 23)?;
    let day = parse_field(day, 1, 31)?;
    let month = parse_field(month, 1, 12)?;
    let weekday = parse_field(weekday, 0, 6)?;

    Ok([minute, hour, day, month, weekday])
}

/// Find the first matching UTC minute strictly after `from`.
pub fn next_run(expression: &str, from: OffsetDateTime) -> Result<OffsetDateTime, CronError> {
    let [minute, hour, day, month, weekday] = parse(expression)?;
    let next_minute = (from.unix_timestamp().div_euclid(60) + 1) * 60;
    let mut candidate =
        OffsetDateTime::from_unix_timestamp(next_minute).map_err(|_| CronError::NoMatch)?;
    for _ in 0..SEARCH_MINUTES {
        if month & (1 << u8::from(candidate.month())) != 0
            && day & (1 << candidate.day()) != 0
            && weekday & (1 << candidate.weekday().number_days_from_sunday()) != 0
            && hour & (1 << candidate.hour()) != 0
            && minute & (1 << candidate.minute()) != 0
        {
            return Ok(candidate);
        }
        candidate = candidate
            .checked_add(Duration::minutes(1))
            .ok_or(CronError::NoMatch)?;
    }
    Err(CronError::NoMatch)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::{Date, Month, PrimitiveDateTime, Time, UtcOffset};

    fn utc(year: i32, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> OffsetDateTime {
        utc_nano(year, month, day, hour, minute, second, 0)
    }

    fn utc_nano(
        year: i32,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
        nanosecond: u32,
    ) -> OffsetDateTime {
        let date = Date::from_calendar_date(year, Month::try_from(month).unwrap(), day).unwrap();
        let time = Time::from_hms_nano(hour, minute, second, nanosecond).unwrap();
        PrimitiveDateTime::new(date, time).assume_utc()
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
    fn parse_int_quirks_whitespace_and_day_names_match_ts() {
        let now = utc(2025, 1, 15, 10, 0, 0);

        // Leading +, decimal prefixes, leading zeros (base 10), and extra range hyphens.
        assert_eq!(next_run("+5 * * * *", now), Ok(utc(2025, 1, 15, 10, 5, 0)));
        assert_eq!(
            next_run("5abc * * * *", now),
            Ok(utc(2025, 1, 15, 10, 5, 0))
        );
        assert_eq!(
            next_run("1foo-3bar * * * *", now),
            Ok(utc(2025, 1, 15, 10, 1, 0))
        );
        assert_eq!(
            next_run("1-2-3 * * * *", now),
            Ok(utc(2025, 1, 15, 10, 1, 0))
        );
        assert_eq!(
            next_run("*/+5xyz * * * *", now),
            Ok(utc(2025, 1, 15, 10, 5, 0))
        );
        assert_eq!(
            next_run("0x10 * * * *", now),
            Ok(utc(2025, 1, 15, 11, 0, 0))
        );
        assert_eq!(next_run("1e2 * * * *", now), Ok(utc(2025, 1, 15, 10, 1, 0)));
        assert_eq!(next_run("08 * * * *", now), Ok(utc(2025, 1, 15, 10, 8, 0)));
        assert_eq!(next_run("09 * * * *", now), Ok(utc(2025, 1, 15, 10, 9, 0)));

        // Reversed ranges are valid and empty, including start > max or end < min.
        assert_eq!(next_run("5-1 * * * *", now), Err(CronError::NoMatch));
        assert_eq!(
            next_run("100-5,10 * * * *", now),
            Ok(utc(2025, 1, 15, 10, 10, 0))
        );
        assert_eq!(
            next_run("* * 5-0,15 * *", now),
            Ok(utc(2025, 1, 15, 10, 1, 0))
        );

        // Values overflowing u64 and JS f64 (Infinity).
        let huge = "9".repeat(400);
        assert_eq!(
            next_run(&format!("*/{huge} * * * *"), now),
            Ok(utc(2025, 1, 15, 11, 0, 0))
        );
        assert_eq!(
            next_run(&format!("{huge}-5,12 * * * *"), now),
            Ok(utc(2025, 1, 15, 10, 12, 0))
        );
        assert_eq!(
            next_run(&format!("{huge} * * * *"), now),
            Err(CronError::InvalidExpression(format!(
                "Invalid cron field value: {huge}"
            )))
        );
        assert_eq!(
            next_run(&format!("1-{huge} * * * *"), now),
            Err(CronError::InvalidExpression(format!(
                "Invalid cron range: 1-{huge}"
            )))
        );

        // Day names are accepted in every field, case-insensitively (including Unicode uppercase).
        assert_eq!(next_run("mon * * * *", now), Ok(utc(2025, 1, 15, 10, 1, 0)));
        assert_eq!(next_run("* * sun * *", now), Err(CronError::NoMatch));
        assert_eq!(
            next_run("* * * * fr\u{0131}", now),
            Ok(utc(2025, 1, 17, 0, 0, 0))
        );
        assert_eq!(
            next_run("* * * * \u{017F}un", now),
            Ok(utc(2025, 1, 19, 0, 0, 0))
        );

        // JS whitespace separators and trimming.
        assert_eq!(
            next_run("\u{FEFF}\t0\u{00A0}9\n*\r*\u{3000}*\u{2028}", now),
            Ok(utc(2025, 1, 16, 9, 0, 0))
        );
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
    fn utc_conversion_subseconds_and_pre_epoch_timestamps() {
        // Non-UTC offsets evaluate against the UTC instant and return UTC.
        let est = utc(2025, 1, 15, 13, 59, 0).to_offset(UtcOffset::from_hms(-5, 0, 0).unwrap());
        let next = next_run("0 9 * * *", est).unwrap();
        assert_eq!(next, utc(2025, 1, 16, 9, 0, 0));
        assert_eq!(next.offset(), UtcOffset::UTC);

        let ist = utc(2025, 1, 15, 10, 0, 45).to_offset(UtcOffset::from_hms(5, 30, 0).unwrap());
        assert_eq!(next_run("*/5 * * * *", ist), Ok(utc(2025, 1, 15, 10, 5, 0)));

        // Sub-minute offset: 10:00:30+00:00:30 == 10:00:00Z -> strictly after is 10:01:00Z.
        let sub_min_offset =
            utc(2025, 1, 15, 10, 0, 0).to_offset(UtcOffset::from_hms(0, 0, 30).unwrap());
        assert_eq!(
            next_run("* * * * *", sub_min_offset),
            Ok(utc(2025, 1, 15, 10, 1, 0))
        );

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

        // Upper boundary of representable OffsetDateTime never panics.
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
