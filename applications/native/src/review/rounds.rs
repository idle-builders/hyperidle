//! review-page.ts: a review's rounds and the pins on one round, derived from the conversation's
//! messages (oldest first, without deleted ones). A round is a review message; the next one names
//! the one it answers. Pins are the sender's flags and the comments anchored to the round.

use crate::reader::string;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Debug, PartialEq)]
pub enum PinState {
    Open,
    Answered,
    Settled,
}

/// One pin and what was said under it.
pub struct Pin<'a> {
    /// The anchor of the comment that opened it, or the flag.
    pub from: &'a Value,
    pub mark: String,
    pub id: &'a str,
    pub part: &'a str,
    pub label: &'a str,
    pub flag: bool,
    pub asker: &'a str,
    pub says: &'a str,
    pub replies: Vec<&'a Value>,
    pub state: PinState,
}

fn payload_redacted(m: &Value) -> bool {
    m.get("payload")
        .and_then(|p| p.get("redacted"))
        .and_then(Value::as_bool)
        == Some(true)
}

fn live(m: &Value) -> bool {
    m.get("deletedAt").is_none_or(Value::is_null) && !payload_redacted(m)
}

fn id(m: &Value) -> &str {
    string(m, "id").unwrap_or_default()
}

fn payload_string<'a>(m: &'a Value, field: &str) -> Option<&'a str> {
    string(m.get("payload")?, field)
}

fn is_round(m: &Value) -> bool {
    string(m, "type") == Some("review") && live(m)
}

pub fn round_of<'a>(messages: &'a [Value], review: &str) -> Option<&'a Value> {
    messages.iter().find(|m| id(m) == review && is_round(m))
}

/// The rounds that led to `review`, first one first, itself last. Empty when it is not there.
pub fn rounds_of<'a>(messages: &'a [Value], review: &str) -> Vec<&'a Value> {
    let mut rounds: Vec<&Value> = Vec::new();
    let mut seen = HashSet::new();
    let mut next = Some(review);
    while let Some(wanted) = next
        && seen.insert(wanted)
        && let Some(round) = round_of(messages, wanted)
    {
        next = payload_string(round, "previousReviewId").filter(|s| !s.is_empty());
        rounds.push(round);
    }
    rounds.reverse();
    rounds
}

/// The round that answers `review`, if one has come.
pub fn next_round_of<'a>(messages: &'a [Value], review: &str) -> Option<&'a Value> {
    messages
        .iter()
        .find(|m| is_round(m) && payload_string(m, "previousReviewId") == Some(review))
}

pub fn flags(round: &Value) -> &[Value] {
    round
        .get("payload")
        .and_then(|p| p.get("flags")?.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// How many flags the rounds before `index` raised: the letters already used.
pub fn flags_before(rounds: &[&Value], index: usize) -> usize {
    rounds.iter().take(index).map(|r| flags(r).len()).sum()
}

/// A, B, … Z, AA, AB, …
fn letter(index: usize) -> String {
    let c = char::from(b'A' + (index % 26) as u8);
    if index < 26 {
        c.into()
    } else {
        format!("{}{c}", letter(index / 26 - 1))
    }
}

/// The pins of one round, in the order the question list reads: comments, then flags.
pub fn pins_of<'a>(
    round: &'a Value,
    messages: &'a [Value],
    letters_before: usize,
    approved: bool,
) -> Vec<Pin<'a>> {
    let review = id(round);
    let comments: Vec<(&Value, &Value)> = messages
        .iter()
        .filter(|m| string(m, "type") == Some("plain") && live(m))
        .filter_map(|m| Some((m, m.get("payload")?.get("anchor")?)))
        .filter(|(_, anchor)| string(anchor, "review") == Some(review))
        .collect();
    let mut by_pin: HashMap<&str, Vec<&Value>> = HashMap::new();
    for (message, anchor) in &comments {
        by_pin
            .entry(string(anchor, "id").unwrap_or_default())
            .or_default()
            .push(*message);
    }
    let sender = |m: &'a Value| string(m, "senderId").unwrap_or_default();

    let mut seen: HashSet<&str> = flags(round)
        .iter()
        .filter_map(|f| string(f, "id"))
        .collect();
    let mut pins = Vec::new();
    for (message, anchor) in &comments {
        let pin = string(anchor, "id").unwrap_or_default();
        if !seen.insert(pin) {
            continue;
        }
        let mut group = by_pin.remove(pin).unwrap_or_default();
        let replies = group.split_off(1.min(group.len()));
        let asker = sender(message);
        let answered = replies.iter().any(|m| sender(m) != asker);
        pins.push(Pin {
            from: anchor,
            mark: (pins.len() + 1).to_string(),
            id: pin,
            part: string(anchor, "part").unwrap_or_default(),
            label: string(anchor, "label").unwrap_or_default(),
            flag: false,
            asker,
            says: payload_string(message, "text").unwrap_or_default(),
            replies,
            state: if answered {
                PinState::Answered
            } else {
                PinState::Open
            },
        });
    }
    for (index, flag) in flags(round).iter().enumerate() {
        let of = |field| string(flag, field).unwrap_or_default();
        let replies = by_pin.get(of("id")).cloned().unwrap_or_default();
        let settled = approved || !replies.is_empty();
        pins.push(Pin {
            from: flag,
            mark: letter(letters_before + index),
            id: of("id"),
            part: of("part"),
            label: of("label"),
            flag: true,
            asker: sender(round),
            says: of("says"),
            replies,
            state: if settled {
                PinState::Settled
            } else {
                PinState::Open
            },
        });
    }
    pins
}

/// Judge.tsx `firstSentence`: `^.+?[.!?](?=\s|$)`, its end replaced by `…` when more follows.
pub fn first_sentence(words: &str) -> String {
    let line = words
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .next()
        .unwrap_or_default();
    let end = line.char_indices().skip(1).find(|&(at, c)| {
        matches!(c, '.' | '!' | '?')
            && words[at + 1..]
                .chars()
                .next()
                .is_none_or(crate::design::content::js_space)
    });
    match end {
        Some((at, _)) if at + 1 < words.len() => format!("{}…", &words[..at]),
        _ => words.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, sender: &str, kind: &str, payload: &str) -> Value {
        crate::local::json(&format!(
            r#"{{"id":"{id}","senderId":"{sender}","type":"{kind}","payload":{payload},"deletedAt":null}}"#
        ))
        .unwrap()
    }

    fn review(id: &str, flags: &[&str], previous: &str) -> Value {
        let flags: Vec<_> = flags
            .iter()
            .map(|f| format!(r#"{{"id":"{f}","part":"page","label":"{f}","says":"{f}?"}}"#))
            .collect();
        let previous = if previous.is_empty() {
            String::new()
        } else {
            format!(r#","previousReviewId":"{previous}""#)
        };
        let payload = format!(
            r#"{{"title":"t","reasoning":[],"flags":[{}]{previous}}}"#,
            flags.join(",")
        );
        message(id, "builder", "review", &payload)
    }

    fn comment(id: &str, sender: &str, pin: &str, review: &str) -> Value {
        let payload = format!(
            r#"{{"text":"{id}","anchor":{{"review":"{review}","id":"{pin}","part":"page","label":"{pin}"}}}}"#
        );
        message(id, sender, "plain", &payload)
    }

    fn thread() -> Vec<Value> {
        vec![
            review("r1", &["a", "b"], ""),
            comment("q1", "finn", "heading", "r1"),
            comment("q1-reply", "builder", "heading", "r1"),
            comment("q2", "finn", "refunds", "r1"),
            comment("a-reply", "finn", "a", "r1"),
            comment("elsewhere", "finn", "x", "r9"),
            review("r2", &["c", "d"], "r1"),
        ]
    }

    fn states<'a>(pins: &'a [Pin<'a>]) -> Vec<(&'a str, &'a str, &'a PinState)> {
        pins.iter()
            .map(|p| (p.mark.as_str(), p.id, &p.state))
            .collect()
    }

    #[test]
    fn the_rounds_run_from_the_first_to_the_asked_one() {
        let thread = thread();
        let ids: Vec<_> = rounds_of(&thread, "r2").into_iter().map(id).collect();
        assert_eq!(ids, ["r1", "r2"]);
        assert_eq!(next_round_of(&thread, "r1").map(id), Some("r2"));
        assert!(next_round_of(&thread, "r2").is_none());
    }

    #[test]
    fn a_pin_stands_by_who_spoke_last_on_it() {
        use PinState::*;
        let thread = thread();
        let pins = pins_of(&thread[0], &thread, 0, false);
        assert_eq!(
            states(&pins),
            [
                ("1", "heading", &Answered),
                ("2", "refunds", &Open),
                ("A", "a", &Settled),
                ("B", "b", &Open),
            ]
        );
    }

    #[test]
    fn letters_go_on_across_rounds_and_approval_settles_flags() {
        use PinState::*;
        let thread = thread();
        let rounds = rounds_of(&thread, "r2");
        let before = flags_before(&rounds, 1);
        assert_eq!(before, 2);
        let pins = pins_of(rounds[1], &thread, before, false);
        assert_eq!(states(&pins), [("C", "c", &Open), ("D", "d", &Open)]);
        let pins = pins_of(rounds[1], &thread, before, true);
        assert_eq!(states(&pins), [("C", "c", &Settled), ("D", "d", &Settled)]);
    }

    #[test]
    fn your_own_second_word_does_not_answer_you() {
        let mut thread = thread();
        thread.push(comment("q2-more", "finn", "refunds", "r1"));
        for approved in [false, true] {
            let pins = pins_of(&thread[0], &thread, 0, approved);
            let refunds = pins.iter().find(|p| p.id == "refunds").unwrap();
            assert_eq!(refunds.state, PinState::Open);
        }
    }

    #[test]
    fn only_the_first_sentence_of_a_reason_is_quoted() {
        for (input, expected) in [
            ("", ""),
            (".", "."),
            (".More", ".More"),
            (". More", ". More"),
            ("A.", "A."),
            ("A. ", "A…"),
            ("A.\n", "A…"),
            ("A.\nB", "A…"),
            ("A\nB. C", "A\nB. C"),
            ("Wrong direction. More.", "Wrong direction…"),
            ("Version 1.5 is wrong! No", "Version 1.5 is wrong…"),
            ("Hello? World", "Hello…"),
            ("Just one.", "Just one."),
            ("No end", "No end"),
            ("😀. Next", "😀…"),
            ("😀.", "😀."),
            ("Wait.\u{00A0}Next", "Wait…"),
            ("Wait.\u{FEFF}Next", "Wait…"),
            ("One.\r\nTwo", "One…"),
            ("One.\u{2028}Two", "One…"),
            ("First line\nThen. More", "First line\nThen. More"),
        ] {
            assert_eq!(first_sentence(input), expected, "{input:?}");
        }
    }

    #[test]
    fn rounds_and_pins_match_old_rules_on_edge_cases() {
        use PinState::*;
        // 3 rounds with 28 flags continue A..Z, AA, AB, AC.
        let big: Vec<String> = (0..26).map(|i| format!("f{i}")).collect();
        let big_refs: Vec<&str> = big.iter().map(String::as_str).collect();
        let three = vec![
            review("r1", &big_refs, ""),
            review("r2", &["f26", "f27"], "r1"),
            review("r3", &["f28"], "r2"),
        ];
        let chain = rounds_of(&three, "r3");
        assert_eq!(
            chain.iter().map(|r| id(r)).collect::<Vec<_>>(),
            ["r1", "r2", "r3"]
        );
        assert_eq!(
            [
                flags_before(&chain, 0),
                flags_before(&chain, 1),
                flags_before(&chain, 2)
            ],
            [0, 26, 28]
        );
        assert_eq!(
            states(&pins_of(chain[1], &three, flags_before(&chain, 1), false)),
            [("AA", "f26", &Open), ("AB", "f27", &Open)]
        );
        assert_eq!(
            states(&pins_of(chain[2], &three, flags_before(&chain, 2), false)),
            [("AC", "f28", &Open)]
        );

        // Deleted and redacted rounds break the chain and are skipped by next_round_of.
        let deleted = crate::local::json(
            r#"{"id":"r2","senderId":"b","type":"review","payload":{"title":"t","reasoning":[],"previousReviewId":"r1"},"deletedAt":"2030-01-02T00:00:00Z"}"#,
        )
        .unwrap();
        let redacted = message("r4", "b", "review", r#"{"redacted":true}"#);
        let broken = vec![
            review("r1", &["a"], ""),
            deleted,
            review("r3", &["c"], "r2"),
            redacted,
            review("r5", &[], "r4"),
        ];
        assert_eq!(
            rounds_of(&broken, "r3")
                .iter()
                .map(|r| id(r))
                .collect::<Vec<_>>(),
            ["r3"]
        );
        assert_eq!(
            rounds_of(&broken, "r5")
                .iter()
                .map(|r| id(r))
                .collect::<Vec<_>>(),
            ["r5"]
        );
        assert!(next_round_of(&broken, "r1").is_none());
        assert!(next_round_of(&broken, "r3").is_none());

        // Cycles terminate cleanly; empty previousReviewId does not match an id-less round.
        let cycle = vec![review("r1", &["a"], "r2"), review("r2", &["b"], "r1")];
        assert_eq!(
            rounds_of(&cycle, "r2")
                .iter()
                .map(|r| id(r))
                .collect::<Vec<_>>(),
            ["r1", "r2"]
        );
        let empty_prev = vec![
            review("", &[], ""),
            message(
                "r1",
                "b",
                "review",
                r#"{"title":"t","reasoning":[],"previousReviewId":""}"#,
            ),
        ];
        assert_eq!(
            rounds_of(&empty_prev, "r1")
                .iter()
                .map(|r| id(r))
                .collect::<Vec<_>>(),
            ["r1"]
        );

        // Comment before review, missing anchor.id (must not panic), flag replied by builder.
        let missing_anchor_id = message(
            "m-no-id",
            "finn",
            "plain",
            r#"{"text":"hi","anchor":{"review":"r1","part":"p","label":"l"}}"#,
        );
        let builder_flag_reply = comment("b-reply", "builder", "fa", "r1");
        let early = comment("early", "finn", "p-early", "r1");
        let edge_thread = vec![
            early,
            review("r1", &["fa", "fb"], ""),
            builder_flag_reply,
            missing_anchor_id,
        ];
        let pins = pins_of(&edge_thread[1], &edge_thread, 0, false);
        assert_eq!(
            states(&pins),
            [
                ("1", "p-early", &Open),
                ("2", "", &Open),
                ("A", "fa", &Settled),
                ("B", "fb", &Open),
            ]
        );
    }
}
