//! Who can be @mentioned (mentionables.ts): agents and people in one list, what the box's
//! picker offers for what is being typed, and who a message names.

use crate::design::{
    content::js_space,
    marks::{Face, initials, program_mark},
};
use crate::reader::string;
use crate::sidebar_lists::program_name;
use rune_json::Value;
use std::collections::HashMap;

/// The agent programs: `@claude` starts a fresh run of Claude.
const PROGRAMS: [(&str, Face); 2] = [("claude", Face::Claude), ("codex", Face::Codex)];

/// How many people the server lists when no number is asked.
const LISTED: usize = 500;

#[derive(Clone, Debug, PartialEq)]
pub struct Mentionable {
    pub id: String,
    pub name: String,
    pub initials: String,
    pub face: Face,
    /// What they do: whose agent, or a person, and their craft.
    pub what: String,
    /// How busy they are: an agent is `idle`, a person only says when away.
    pub load: &'static str,
    /// An agent program, not a member.
    pub program: bool,
}

/// `rows` are the workspace's people as `search_users` lists them, runs included or not.
pub fn mentionables<'a>(rows: impl Iterator<Item = &'a Value>, you: &str) -> Vec<Mentionable> {
    let users: Vec<&Value> = rows
        .filter(|u| u.get("run").and_then(Value::as_bool) != Some(true))
        .take(LISTED)
        .collect();
    let field = |u: &'a Value, name| string(u, name).unwrap_or("");
    let by_id: HashMap<&str, &Value> = users.iter().map(|&u| (field(u, "id"), u)).collect();
    let mut list: Vec<Mentionable> = users
        .iter()
        .filter(|&&u| {
            field(u, "id") != you && field(u, "role") != "system" && field(u, "status") != "retired"
        })
        .map(|&u| {
            let human = field(u, "kind") == "human";
            let owner_id = field(u, "ownerUserId");
            let owner = (!owner_id.is_empty())
                .then(|| by_id.get(owner_id))
                .flatten();
            let whose = if human {
                "Person".into()
            } else if !owner_id.is_empty() && owner_id == you {
                "Your agent".into()
            } else if let Some(owner) = owner {
                let name = field(owner, "name");
                format!("{}'s agent", name.split(' ').next().unwrap_or(name))
            } else {
                "Agent".into()
            };
            let discipline = field(u, "discipline");
            let name = field(u, "name");
            Mentionable {
                id: field(u, "id").into(),
                name: name.into(),
                initials: initials(name),
                face: if human { Face::Person } else { Face::Other },
                what: if discipline.is_empty() {
                    whose
                } else {
                    format!("{whose} · {discipline}")
                },
                load: match (human, field(u, "status")) {
                    (false, _) => "idle",
                    (true, "active") => "",
                    (true, _) => "away",
                },
                program: false,
            }
        })
        .collect();
    // A named agent with a program's name wins the mention, so the program is left out.
    let taken = |program: &str| {
        users.iter().any(|&u| {
            field(u, "role") != "system" && field(u, "name").eq_ignore_ascii_case(program)
        })
    };
    list.extend(
        PROGRAMS
            .iter()
            .filter(|(program, _)| !taken(program))
            .map(|&(program, face)| Mentionable {
                id: format!("program:{program}"),
                name: program.into(),
                initials: program_mark(program),
                face,
                what: format!("Starts a new {} run", program_name(program)),
                load: "",
                program: true,
            }),
    );
    list
}

/// Exact matches lead, then prefixes, then names containing the query.
pub fn matching(mut all: Vec<Mentionable>, query: &str) -> Vec<Mentionable> {
    let query = query.to_lowercase();
    all.retain(|m| m.name.to_lowercase().contains(&query));
    all.sort_by_cached_key(|m| {
        let name = m.name.to_lowercase();
        (name != query, !name.starts_with(&query))
    });
    all
}

/// The `@query` being typed right before the caret: where its `@` is, and the query.
pub fn typed_mention(text: &str, caret: usize) -> Option<(usize, &str)> {
    let before = &text[..caret];
    let at = before.rfind('@')?;
    let query = &before[at + 1..];
    let starts_a_word = before[..at].chars().next_back().is_none_or(js_space);
    let spaced = query
        .chars()
        .zip(query.chars().skip(1))
        .any(|(a, b)| js_space(a) && js_space(b));
    (starts_a_word
        && !query.contains('\n')
        && query.encode_utf16().count() <= 40
        && !query.starts_with(' ')
        && !spaced)
        .then_some((at, query))
}

/// Who `text` names, each with the `@…` that names them (mention.ts `resolveMentionsInText`).
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "package 6.5 starts a conversation with it")
)]
pub fn mentioned_in<'a>(text: &str, options: &'a [Mentionable]) -> Vec<(&'a Mentionable, String)> {
    const MOST: usize = 20;
    let mut by_id: Vec<&Mentionable> = options.iter().collect();
    by_id.sort_by(|a, b| a.id.cmp(&b.id));
    let mut names = HashMap::new();
    for option in by_id {
        names.entry(option.name.to_lowercase()).or_insert(option);
    }
    // `@claude/design` is the program, unless someone goes by exactly that.
    for (at, _) in text.match_indices('@') {
        if !text[..at].chars().next_back().is_none_or(js_space) {
            continue;
        }
        let Some((program, rest)) = text[at + 1..].split_once('/') else {
            continue;
        };
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        let program = program.to_lowercase();
        if let Some(&entry) = names.get(&program).filter(|entry| entry.program)
            && end > 0
        {
            names
                .entry(format!("{program}/{}", rest[..end].to_lowercase()))
                .or_insert(entry);
        }
    }
    let longest = names.keys().map(|name| name.chars().count()).max();
    let mut found: Vec<(&Mentionable, String)> = Vec::new();
    for (at, _) in text.match_indices('@') {
        if found.len() == MOST || !text[..at].chars().next_back().is_none_or(js_space) {
            continue;
        }
        let tail = &text[at + 1..];
        // The longest name standing here, followed by the end or what is no letter or digit.
        let best = tail
            .char_indices()
            .take(longest.unwrap_or(0))
            .map(|(i, c)| i + c.len_utf8())
            .filter(|&end| {
                !tail[end..]
                    .chars()
                    .next()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            })
            .filter_map(|end| {
                names
                    .get(&tail[..end].to_lowercase())
                    .map(|&option| (end, option))
            })
            .last();
        if let Some((end, option)) = best
            && !found.iter().any(|(seen, _)| seen.id == option.id)
        {
            found.push((option, format!("@{}", &tail[..end])));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    //! mentionables.test.ts.

    use super::*;

    fn list(rows: &str) -> Vec<Mentionable> {
        let rows = crate::local::json(rows).unwrap();
        mentionables(rows.as_array().unwrap().iter(), "me")
    }

    fn names(found: &[Mentionable]) -> Vec<&str> {
        found.iter().map(|m| m.name.as_str()).collect()
    }

    fn mentioned(text: &str, rows: &str) -> Vec<(String, String)> {
        let options = list(rows);
        mentioned_in(text, &options)
            .into_iter()
            .map(|(m, source)| (m.id.clone(), source))
            .collect()
    }

    fn pair(id: &str, source: &str) -> (String, String) {
        (id.into(), source.into())
    }

    #[test]
    fn agents_and_people_are_one_list_with_whose_their_craft_and_their_load() {
        let found = list(
            r#"[
            {"id":"me","name":"Finn Olsen","kind":"human","status":"active"},
            {"id":"b","name":"Builder","kind":"ai","ownerUserId":"me","discipline":"Engineering","status":"active"},
            {"id":"d","name":"Designer","kind":"ai","ownerUserId":"maya","discipline":"Design","status":"active"},
            {"id":"f","name":"Facilitation","kind":"ai","status":"active"},
            {"id":"maya","name":"Maya Chen","kind":"human","discipline":"Support","status":"active"},
            {"id":"gone","name":"Old Hand","kind":"human","status":"inactive"},
            {"id":"sys","name":"System","kind":"ai","role":"system","status":"active"},
            {"id":"r","name":"Retired","kind":"ai","status":"retired"}
        ]"#,
        );
        let told: Vec<_> = found
            .iter()
            .filter(|m| !m.program)
            .map(|m| (m.name.as_str(), m.what.as_str(), m.load))
            .collect();
        assert_eq!(
            told,
            [
                ("Builder", "Your agent · Engineering", "idle"),
                ("Designer", "Maya's agent · Design", "idle"),
                ("Facilitation", "Agent", "idle"),
                ("Maya Chen", "Person · Support", ""),
                ("Old Hand", "Person", "away"),
            ]
        );
    }

    #[test]
    fn exact_names_lead_then_prefixes_then_names_containing_it() {
        let all = list(
            r#"[{"id":"a","name":"Rebuild bot"},{"id":"b","name":"Builder"},{"id":"c","name":"Bu"}]"#,
        );
        assert_eq!(
            names(&matching(all.clone(), "bu")),
            ["Bu", "Builder", "Rebuild bot"]
        );
        assert!(matching(all, "zz").is_empty());
    }

    #[test]
    fn a_longer_name_wins_over_a_program_with_the_same_start() {
        let rows = r#"[{"id":"person","name":"Claude Smith","kind":"ai"}]"#;
        assert_eq!(
            names(&matching(list(rows), "claude")),
            ["claude", "Claude Smith"]
        );
        assert_eq!(
            mentioned("@Claude Smith can you look?", rows),
            [pair("person", "@Claude Smith")]
        );
        assert_eq!(
            mentioned("@claude/design can you look?", rows),
            [pair("program:claude", "@claude/design")]
        );
    }

    #[test]
    fn the_winning_name_stands_for_the_alias_and_for_equal_names() {
        assert_eq!(
            mentioned("@CLAUDE/Équipe-2", "[]"),
            [pair("program:claude", "@CLAUDE/Équipe-2")]
        );
        let two = r#"[{"id":"z","name":"Claude"},{"id":"a","name":"claude"}]"#;
        assert_eq!(mentioned("@claude/design", two), [pair("a", "@claude")]);
    }

    #[test]
    fn a_hidden_person_still_takes_a_programs_name() {
        let found = list(
            r#"[{"id":"me","name":"Claude","kind":"human"},{"id":"old","name":"Codex","status":"retired"}]"#,
        );
        assert!(found.is_empty(), "{found:?}");
    }

    #[test]
    fn system_and_run_users_never_shadow_programs_and_unowned_agent_is_not_yours() {
        let rows = crate::local::json(
            r#"[
            {"id":"sys","name":"Claude","kind":"ai","role":"system"},
            {"id":"run","name":"Codex","kind":"ai","run":true},
            {"id":"a","name":"Helper","kind":"ai"}
        ]"#,
        )
        .unwrap();
        // With `you == ""` (before open_user), an unowned agent is still "Agent", not "Your agent".
        let found = mentionables(rows.as_array().unwrap().iter(), "");
        assert_eq!(
            found
                .iter()
                .map(|m| (m.id.as_str(), m.what.as_str()))
                .collect::<Vec<_>>(),
            [
                ("a", "Agent"),
                ("program:claude", "Starts a new Claude run"),
                ("program:codex", "Starts a new Codex run"),
            ]
        );
    }

    #[test]
    fn programs_are_offered_unless_a_named_agent_answers_to_the_name() {
        let found = list(r#"[{"id":"a","name":"Claude","kind":"ai"}]"#);
        let programs: Vec<_> = found
            .iter()
            .filter(|m| m.program)
            .map(|m| (m.name.as_str(), m.what.as_str(), m.initials.as_str()))
            .collect();
        assert_eq!(programs, [("codex", "Starts a new Codex run", "CX")]);
        assert_eq!(names(&matching(list("[]"), "cl")), ["claude"]);
    }

    #[test]
    fn odd_names_boundaries_aliases_and_long_messages_match_old_ts() {
        let rows = r#"[
            {"id":"me","name":"Finn Olsen","kind":"human"},
            {"id":"u-dot","name":"Dr. Maya","kind":"human"},
            {"id":"u-slash","name":"Dev/Ops","kind":"ai"},
            {"id":"u-eq-2","name":"Alex","kind":"ai"},
            {"id":"u-eq-1","name":"alex","kind":"human"},
            {"id":"u-ret","name":"Retired","kind":"ai","status":"retired"},
            {"id":"u-owner-ret","name":"Orphan","kind":"ai","ownerUserId":"u-ret"},
            {"id":"u-alias","name":"Claude/Sol","kind":"human"}
        ]"#;
        let options = list(rows);
        assert_eq!(
            options
                .iter()
                .find(|m| m.id == "u-owner-ret")
                .map(|m| m.what.as_str()),
            Some("Retired's agent")
        );
        for (text, expected) in [
            (
                "hi @Dr. Maya, check @Dev/Ops.",
                vec![pair("u-dot", "@Dr. Maya"), pair("u-slash", "@Dev/Ops")],
            ),
            ("hi @Dr. Maya/extra", vec![pair("u-dot", "@Dr. Maya")]),
            (
                "hi @claude/design and @codex/qa",
                vec![
                    pair("program:claude", "@claude/design"),
                    pair("program:codex", "@codex/qa"),
                ],
            ),
            (
                "hi @claude/design/sub",
                vec![pair("program:claude", "@claude/design")],
            ),
            (
                "hi @claude/ and @claude/a-b_1",
                vec![pair("program:claude", "@claude")],
            ),
            // A real user named "Claude/Sol" beats the synthetic program alias.
            ("hi @claude/sol", vec![pair("u-alias", "@claude/sol")]),
            ("hi @alex and @Alex", vec![pair("u-eq-1", "@alex")]),
            ("hi @Retired and @Finn Olsen", vec![]),
            ("email a@Dev/Ops.com and (@Dr. Maya)", vec![]),
            ("line1\n@Dr. Maya", vec![pair("u-dot", "@Dr. Maya")]),
            ("tab\t@Dev/Ops", vec![pair("u-slash", "@Dev/Ops")]),
        ] {
            let got: Vec<_> = mentioned_in(text, &options)
                .into_iter()
                .map(|(m, s)| (m.id.clone(), s))
                .collect();
            assert_eq!(got, expected, "{text:?}");
        }
        // A 16KB message with a mention at the front resolves in bounded work.
        let huge = format!("@Dr. Maya {}", "word ".repeat(3200));
        let got: Vec<_> = mentioned_in(&huge, &options)
            .into_iter()
            .map(|(m, s)| (m.id.clone(), s))
            .collect();
        assert_eq!(got, [pair("u-dot", "@Dr. Maya")]);
    }

    #[test]
    fn a_mention_is_an_at_starting_a_word_right_before_the_caret() {
        for (text, out) in [
            ("@bu", Some((0, "bu"))),
            ("hi @Maya Ch", Some((3, "Maya Ch"))),
            ("hi @", Some((3, ""))),
            ("hi,@bu", None),
            ("hi.@bu", None),
            ("(@bu", None),
            ("me@maya", None),
            ("hi\n@bu", Some((3, "bu"))),
            ("hi\r\n@bu", Some((4, "bu"))),
            ("@ bu", None),
            ("@\tbu", Some((0, "\tbu"))),
            ("@\u{a0}bu", Some((0, "\u{a0}bu"))),
            ("@Maya  ", None),
            ("@Maya \t", None),
            ("@Maya\tb", Some((0, "Maya\tb"))),
            ("@Maya\nx", None),
            ("hi @foo @bar", Some((8, "bar"))),
            ("hi @@bar", None),
            ("🦀 é @Zo", Some(("🦀 é ".len(), "Zo"))),
            ("é\u{a0}@Zo", Some((4, "Zo"))),
        ] {
            assert_eq!(typed_mention(text, text.len()), out, "{text:?}");
        }
        // Forty of the old app's characters, where an emoji is two.
        let ascii40 = format!("@{}", "a".repeat(40));
        assert!(typed_mention(&ascii40, ascii40.len()).is_some());
        let ascii41 = format!("{ascii40}a");
        assert!(typed_mention(&ascii41, ascii41.len()).is_none());
        let long = format!("@{}", "🦀".repeat(20));
        assert!(typed_mention(&long, long.len()).is_some());
        let longer = format!("{long}a");
        assert!(typed_mention(&longer, longer.len()).is_none());
    }
}
