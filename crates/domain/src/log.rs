//! The shape of a log line, as the old app wrote it. What goes to stderr ends up in the
//! workspace's log file; a line that cannot be written is dropped.
use serde_json::Value;
use std::io::{Write, stderr};
use time::{
    OffsetDateTime, UtcOffset,
    format_description::well_known::{
        Iso8601,
        iso8601::{Config, TimePrecision},
    },
};

/// ISO 8601 in UTC with milliseconds.
pub fn timestamp(at: OffsetDateTime) -> String {
    const CONFIG: u128 = Config::DEFAULT
        .set_time_precision(TimePrecision::Second {
            decimal_digits: std::num::NonZeroU8::new(3),
        })
        .encode();
    at.to_offset(UtcOffset::UTC)
        .format(&Iso8601::<CONFIG>)
        .expect("UTC timestamp")
}

/// `<time> <LEVEL> [<pkg>] <message> <extras>`. `Value::Null` means no extras.
pub fn line(level: &str, pkg: &str, message: &str, extra: &Value) -> String {
    let at = timestamp(OffsetDateTime::now_utc());
    with_extras(format!("{at} {level} [{pkg}] {message}"), extra)
}

fn with_extras(line: String, extra: &Value) -> String {
    match extra {
        Value::Null => line,
        extra => format!("{line} {extra}"),
    }
}

/// Writes a whole line to stderr in a single write so concurrent processes stay intact.
pub fn write(mut line: String) {
    // Not eprintln!, which panics when stderr is gone.
    line.push('\n');
    let _ = stderr().write_all(line.as_bytes());
}

pub fn info(pkg: &str, message: &str, extra: Value) {
    write(line("INFO", pkg, message, &extra));
}

pub fn warn(pkg: &str, message: &str, extra: Value) {
    write(line("WARN", pkg, message, &extra));
}

pub fn error(pkg: &str, message: &str, extra: Value) {
    write(line("ERROR", pkg, message, &extra));
}

/// The old desktop app's own lines carried no level.
pub fn desktop(message: &str, extra: Value) {
    let at = timestamp(OffsetDateTime::now_utc());
    write(with_extras(format!("{at} [desktop] {message}"), &extra));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parts(line: &str) -> (&str, &str) {
        let (at, rest) = line.split_once(' ').unwrap();
        assert_eq!((at.len(), &at[10..11], &at[23..]), (24, "T", "Z"), "{at}");
        (at, rest)
    }

    #[test]
    fn a_line_has_time_level_package_message_and_extras() {
        let made = line(
            "INFO",
            "test",
            "request",
            &json!({"method":"GET","path":"/health"}),
        );
        assert_eq!(
            parts(&made).1,
            r#"INFO [test] request {"method":"GET","path":"/health"}"#
        );
        assert_eq!(
            parts(&line("ERROR", "test", "fail", &Value::Null)).1,
            "ERROR [test] fail"
        );
    }

    #[test]
    fn a_time_is_utc_with_milliseconds() {
        let at = OffsetDateTime::from_unix_timestamp(1_767_575_400).unwrap();
        assert_eq!(timestamp(at), "2026-01-05T01:10:00.000Z");
    }

    #[test]
    fn warn_and_desktop_lines_match_old_shape() {
        assert_eq!(
            parts(&line("WARN", "runner", "retrying", &json!({"status": 503}))).1,
            r#"WARN [runner] retrying {"status":503}"#
        );
        let at = timestamp(OffsetDateTime::from_unix_timestamp(1_767_575_400).unwrap());
        assert_eq!(
            with_extras(format!("{at} [desktop] startApp"), &json!({"port": 1})),
            r#"2026-01-05T01:10:00.000Z [desktop] startApp {"port":1}"#
        );
        assert_eq!(
            with_extras(format!("{at} [desktop] boot"), &Value::Null),
            "2026-01-05T01:10:00.000Z [desktop] boot"
        );
    }
}
