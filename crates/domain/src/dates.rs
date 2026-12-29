//! Moments as UTC calendar parts, and RFC 3339 texts read back into moments.
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SECOND: i128 = 1_000_000_000;
pub const DAY: Duration = Duration::from_secs(86_400);

/// A moment as the calendar and clock of UTC show it.
pub struct Utc {
    pub year: i64,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub nanosecond: u32,
    /// 0 is Sunday.
    pub weekday: u8,
}

pub fn unix_nanos(at: SystemTime) -> i128 {
    match at.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_nanos() as i128,
        Err(before) => -(before.duration().as_nanos() as i128),
    }
}

pub fn from_unix_nanos(nanos: i128) -> SystemTime {
    let size = nanos.unsigned_abs();
    let second = SECOND.unsigned_abs();
    let span = Duration::new((size / second) as u64, (size % second) as u32);
    if nanos < 0 {
        UNIX_EPOCH - span
    } else {
        UNIX_EPOCH + span
    }
}

pub fn utc(at: SystemTime) -> Utc {
    let nanos = unix_nanos(at);
    let seconds = nanos.div_euclid(SECOND) as i64;
    let (days, of_day) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil(days);
    Utc {
        year,
        month,
        day,
        hour: (of_day / 3600) as u8,
        minute: (of_day / 60 % 60) as u8,
        second: (of_day % 60) as u8,
        nanosecond: nanos.rem_euclid(SECOND) as u32,
        // 1970 began on a Thursday.
        weekday: (days + 4).rem_euclid(7) as u8,
    }
}

/// Year, month and day of the day that many days after 1970-01-01.
// The two conversions are Howard Hinnant's, of the Gregorian calendar's 400 year round.
fn civil(days: i64) -> (i64, u8, u8) {
    let days = days + 719_468;
    let (era, of_era) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    // Months counted from March, so that the leap day comes last.
    let month = (5 * of_year + 2) / 153;
    let day = (of_year - (153 * month + 2) / 5 + 1) as u8;
    let month = if month < 10 { month + 3 } else { month - 9 } as u8;
    (year + era * 400 + i64::from(month <= 2), month, day)
}

fn days(year: i64, month: u8, day: u8) -> i64 {
    let year = year - i64::from(month <= 2);
    let (era, of_era) = (year.div_euclid(400), year.rem_euclid(400));
    let month = i64::from((month + 9) % 12);
    let of_year = (153 * month + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// The moment with these UTC parts, if the calendar and clock have them.
pub fn from_utc(
    year: i64,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
    nanosecond: u32,
) -> Option<SystemTime> {
    if !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let days = days(year, month, day);
    // A day the month does not have comes back as another one.
    if civil(days) != (year, month, day) || nanosecond >= 1_000_000_000 {
        return None;
    }
    let of_day = u32::from(hour) * 3600 + u32::from(minute) * 60 + u32::from(second);
    let seconds = i128::from(days * 86_400 + i64::from(of_day));
    Some(from_unix_nanos(seconds * SECOND + i128::from(nanosecond)))
}

/// Reads `2025-01-31T16:17:00.5+01:00` into the moment and the seconds its clock is ahead of UTC.
/// Any one byte may stand between date and time, `Z` may be small, and digits past the ninth
/// after the second are dropped. A leap second, only at the end of a month, reads as the last
/// nanosecond before it.
pub fn parse_rfc3339(text: &str) -> Option<(SystemTime, i64)> {
    fn number(text: &[u8]) -> Option<u32> {
        text.iter().try_fold(0, |sum, byte| {
            byte.is_ascii_digit()
                .then(|| sum * 10 + u32::from(byte - b'0'))
        })
    }
    let text = text.as_bytes();
    let (head, mut rest) = text.split_at_checked(19)?;
    if head[4] != b'-' || head[7] != b'-' || head[13] != b':' || head[16] != b':' {
        return None;
    }
    let two = |at: usize| number(&head[at..at + 2]).map(|n| n as u8);
    let year = i64::from(number(&head[..4])?);
    let (month, day) = (two(5)?, two(8)?);
    let (hour, minute, mut second) = (two(11)?, two(14)?, two(17)?);

    let mut nanosecond = 0;
    if let Some(after) = rest.strip_prefix(b".") {
        let digits = after
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        let kept = digits.min(9);
        nanosecond = number(&after[..kept])? * 10u32.pow(9 - kept as u32);
        rest = &after[digits..];
    }
    let offset = match rest {
        [b'Z' | b'z'] => 0,
        [sign @ (b'+' | b'-'), h1, h2, b':', m1, m2] => {
            let (hours, minutes) = (number(&[*h1, *h2])?, number(&[*m1, *m2])?);
            if hours > 23 || minutes > 59 {
                return None;
            }
            let ahead = i64::from(hours * 3600 + minutes * 60);
            if *sign == b'-' { -ahead } else { ahead }
        }
        _ => return None,
    };
    let leap = second == 60;
    if leap {
        (second, nanosecond) = (59, 999_999_999);
    }
    let local = from_utc(year, month, day, hour, minute, second, nanosecond)?;
    let at = from_unix_nanos(unix_nanos(local) - i128::from(offset) * SECOND);
    if leap {
        let next = utc(at + Duration::from_nanos(1));
        if (next.day, next.hour, next.minute, next.second) != (1, 0, 0, 0) {
            return None;
        }
    }
    Some((at, offset))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_calendar_and_the_clock_of_utc() {
        for (seconds, nanos, parts, weekday) in [
            (0, 0, (1970, 1, 1, 0, 0, 0), 4),
            (-1, 999_000_000, (1969, 12, 31, 23, 59, 59), 3),
            (951_782_400, 0, (2000, 2, 29, 0, 0, 0), 2),
            (4_107_542_399, 0, (2100, 2, 28, 23, 59, 59), 0),
            (4_107_542_400, 0, (2100, 3, 1, 0, 0, 0), 1),
            (1_767_575_400, 12, (2026, 1, 5, 1, 10, 0), 1),
            (-62_167_219_200, 0, (0, 1, 1, 0, 0, 0), 6),
            (253_402_300_799, 0, (9999, 12, 31, 23, 59, 59), 5),
        ] {
            let at = from_unix_nanos(seconds * SECOND + nanos);
            let u = utc(at);
            assert_eq!((u.year, u.month, u.day, u.hour, u.minute, u.second), parts);
            assert_eq!((u.nanosecond, u.weekday), (nanos as u32, weekday));
            let (y, mo, d, h, mi, s) = parts;
            assert_eq!(from_utc(y, mo, d, h, mi, s, nanos as u32), Some(at));
        }
        for (y, mo, d, h, mi, s, n) in [
            (2023, 2, 29, 0, 0, 0, 0),
            (2100, 2, 29, 0, 0, 0, 0),
            (2025, 4, 31, 0, 0, 0, 0),
            (2025, 0, 1, 0, 0, 0, 0),
            (2025, 13, 1, 0, 0, 0, 0),
            (2025, 1, 0, 0, 0, 0, 0),
            (2025, 1, 1, 24, 0, 0, 0),
            (2025, 1, 1, 0, 60, 0, 0),
            (2025, 1, 1, 0, 0, 60, 0),
            (2025, 1, 1, 0, 0, 0, 1_000_000_000),
        ] {
            assert_eq!(from_utc(y, mo, d, h, mi, s, n), None);
        }
    }

    #[test]
    fn rfc3339_texts_are_read_and_others_refused() {
        // Seconds since 1970, nanoseconds, offset in seconds.
        for (text, seconds, nanos, offset) in [
            ("2026-01-05T01:10:00Z", 1_767_575_400, 0, 0),
            ("2026-01-05t01:10:00z", 1_767_575_400, 0, 0),
            ("2026-01-05 01:10:00.5Z", 1_767_575_400, 500_000_000, 0),
            ("2026-01-05_01:10:00.000000001234Z", 1_767_575_400, 1, 0),
            ("2026-01-05T06:40:00+05:30", 1_767_575_400, 0, 19_800),
            ("2026-01-04T02:11:00-22:59", 1_767_575_400, 0, -82_740),
            ("2016-12-31T23:59:60Z", 1_483_228_799, 999_999_999, 0),
            (
                "2017-01-01T00:59:60.5+01:00",
                1_483_228_799,
                999_999_999,
                3600,
            ),
            ("0000-01-01T00:00:00+23:59", -62_167_305_540, 0, 86_340),
        ] {
            let at = from_unix_nanos(seconds * SECOND + nanos);
            assert_eq!(parse_rfc3339(text), Some((at, offset)), "{text}");
        }
        for text in [
            "",
            "2026-01-05",
            "2026-01-05T01:10Z",
            "2026-01-05T01:10:00",
            "2026-01-05T01:10:00.Z",
            "2026-01-05T01:10:00,5Z",
            "2026-01-05T01:10:00ZZ",
            "2026-01-05T01:10:00 Z",
            "2026-01-05T01:10:00+0100",
            "2026-01-05T01:10:00+01",
            "2026-01-05T01:10:00+24:00",
            "2026-01-05T01:10:00+01:60",
            "2026/01/05T01:10:00Z",
            "26-01-05T01:10:00Z",
            "+2026-01-05T01:10:00Z",
            "2026-1-05T01:10:00Z",
            "2026-02-29T01:10:00Z",
            "2026-13-01T01:10:00Z",
            "2026-01-05T24:00:00Z",
            "2026-01-05T01:60:00Z",
            "2026-01-05T01:10:61Z",
            "2026-01-05T01:10:60Z",
            "2016-12-30T23:59:60Z",
            "2016-12-31T23:59:60+01:00",
            "2026-01-0éT01:10:00Z",
        ] {
            assert_eq!(parse_rfc3339(text), None, "{text:?}");
        }
    }
}
