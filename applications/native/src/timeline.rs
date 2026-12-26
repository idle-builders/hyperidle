//! A conversation read top to bottom (thread-page.ts, thread-timeline.ts). Messages from one
//! sender close together read as one block; a verdict or an answer is a small event.

use crate::{
    reader::{parse_iso_ms, redacted, string},
    sidebar_lists::{MONTHS, WEEKDAYS, month_and_day},
};
use rune_json::Value;
use std::collections::HashMap;

/// One sender's messages this close together share one name and time.
const RUN_MS: i64 = 5 * 60_000;
const DAY_MS: i64 = 86_400_000;

#[derive(Debug, PartialEq)]
pub enum Entry<'a> {
    Said {
        sender: &'a str,
        at: &'a str,
        rows: Vec<&'a Value>,
    },
    Event {
        id: &'a str,
        words: String,
    },
    Huddle {
        row: &'a Value,
        /// Plain messages sent during the huddle.
        rows: Vec<&'a Value>,
    },
}

/// `open_thread` returns newest first. The page shows oldest first, without deleted messages.
pub fn messages(raw: &[Value]) -> Vec<Value> {
    raw.iter()
        .rev()
        .filter(|m| m.get("deletedAt").is_none_or(|v| v.is_null()))
        .cloned()
        .collect()
}

/// The answer or verdict that resolved each ask or review: the latest one still visible.
/// `messages` oldest first.
#[cfg_attr(not(test), expect(dead_code, reason = "6.3 cards show it"))]
pub fn resolving(messages: &[Value]) -> HashMap<&str, &Value> {
    messages
        .iter()
        .filter(|m| matches!(string(m, "type"), Some("answer" | "verdict")) && !redacted(m))
        .filter_map(|m| Some((string(m.get("payload")?, "resolvesMessageId")?, m)))
        .collect()
}

fn payload_redacted(row: &Value) -> bool {
    row.get("payload")
        .and_then(|p| p.get("redacted"))
        .and_then(Value::as_bool)
        == Some(true)
}

/// `messages` oldest first. `who` names a sender the way an event says it ("You", "Maya").
pub fn timeline<'a>(messages: &'a [Value], who: impl Fn(&str) -> String) -> Vec<Entry<'a>> {
    let field = |m: &'a Value, key| string(m, key).unwrap_or_default();
    let titles: HashMap<&str, &str> = messages
        .iter()
        .filter(|m| string(m, "type") == Some("review") && !payload_redacted(m))
        .filter_map(|m| Some((string(m, "id")?, string(m.get("payload")?, "title")?)))
        .collect();
    let mut sorted: Vec<&Value> = messages.iter().collect();
    sorted.sort_by_key(|m| field(m, "createdAt"));
    let mut out: Vec<Entry<'a>> = Vec::new();
    let mut huddles: HashMap<&str, usize> = HashMap::new();
    for m in sorted {
        let kind = field(m, "type");
        let payload = m.get("payload");
        if kind == "huddle" {
            huddles.insert(field(m, "id"), out.len());
            out.push(Entry::Huddle {
                row: m,
                rows: Vec::new(),
            });
            continue;
        }
        if kind == "plain"
            && let Some(&at) = payload
                .and_then(|p| string(p, "huddle"))
                .and_then(|id| huddles.get(id))
            && let Entry::Huddle { rows, .. } = &mut out[at]
        {
            rows.push(m);
            continue;
        }
        if matches!(kind, "verdict" | "answer") && !payload_redacted(m) {
            let by = who(field(m, "senderId"));
            let part = |key| payload.and_then(|p| string(p, key));
            let words = if kind == "answer" {
                match part("option") {
                    Some(option) => format!("{by} went with {option}"),
                    None => format!("{by} answered: {}", part("text").unwrap_or_default()),
                }
            } else {
                let title = part("resolvesMessageId")
                    .and_then(|id| titles.get(id).copied())
                    .unwrap_or("the review");
                let verb = if part("decision") == Some("approve") {
                    "approved"
                } else {
                    "rejected"
                };
                format!("{by} {verb} {title}")
            };
            out.push(Entry::Event {
                id: field(m, "id"),
                words,
            });
            continue;
        }
        let sender = field(m, "senderId");
        let made = |m: &Value| string(m, "createdAt").and_then(parse_iso_ms);
        match out.last_mut() {
            Some(Entry::Said {
                sender: last, rows, ..
            }) if *last == sender
                && rows
                    .last()
                    .and_then(|&last| made(last))
                    .zip(made(m))
                    .is_some_and(|(last, next)| next - last <= RUN_MS) =>
            {
                rows.push(m);
            }
            _ => out.push(Entry::Said {
                sender,
                at: field(m, "createdAt"),
                rows: vec![m],
            }),
        }
    }
    out
}

/// A message's time: just the clock today, the day before it otherwise. Times are local, by
/// `offset`'s seconds east of UTC at a moment.
pub fn clock(at: &str, now_ms: i64, offset: impl Fn(i64) -> i64) -> String {
    let Some(at) = parse_iso_ms(at) else {
        return String::new();
    };
    let local = |ms: i64| ms + offset(ms) * 1000;
    let (there, now) = (local(at), local(now_ms));
    let minutes = there.rem_euclid(DAY_MS) / 60_000;
    let time = format!("{:02}:{:02}", minutes / 60, minutes % 60);
    let day = there.div_euclid(DAY_MS);
    match now.div_euclid(DAY_MS) - day {
        0 => time,
        1 => format!("yesterday {time}"),
        // 1 January 1970 was a Thursday.
        ..7 => format!("{} {time}", WEEKDAYS[(day + 4).rem_euclid(7) as usize]),
        _ => {
            let (month, date) = month_and_day(day);
            format!("{date} {} {time}", MONTHS[month])
        }
    }
}

#[cfg(test)]
mod tests;
