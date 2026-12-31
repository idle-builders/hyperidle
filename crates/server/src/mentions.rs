use hyperidle_domain::js_space;
use hyperidle_domain::sort;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const MAX_MENTIONS_PER_MESSAGE: usize = 20;

pub struct Mentions {
    pub refs: Vec<Value>,
    pub programs: Vec<(usize, String, Option<String>)>,
    pub mentioned: Vec<String>,
    pub added: Vec<String>,
}

pub fn resolve(
    text: &str,
    existing: &[Value],
    members: &[String],
    sender: &str,
    users: &[(&str, &str, bool)],
    explicit: bool,
) -> Mentions {
    let members: HashSet<&str> = members.iter().map(String::as_str).collect();
    let mut result = Mentions {
        refs: existing.to_vec(),
        programs: Vec::new(),
        mentioned: Vec::new(),
        added: Vec::new(),
    };

    if explicit {
        result.mentioned.extend(
            existing
                .iter()
                .filter(|reference| reference["kind"] == "mention")
                .filter_map(|reference| reference["identityId"].as_str())
                .filter(|id| *id != sender)
                .map(str::to_owned),
        );
    } else if text.contains('@') {
        resolve_text(text, users, &members, sender, &mut result);
    }
    result.added.extend(
        result
            .mentioned
            .iter()
            .filter(|id| !members.contains(id.as_str()))
            .cloned(),
    );
    result
}

fn resolve_text(
    text: &str,
    users: &[(&str, &str, bool)],
    members: &HashSet<&str>,
    sender: &str,
    result: &mut Mentions,
) {
    let mut pool = users.to_vec();
    pool.sort_by(|a, b| {
        members
            .contains(b.0)
            .cmp(&members.contains(a.0))
            .then_with(|| sort::names(a.0, b.0))
    });
    let mut names = HashMap::new();
    for &(id, name, _) in &pool {
        names.entry(id.to_lowercase()).or_insert((id, name));
    }
    for (id, name, run) in pool {
        if !run {
            names.entry(name.to_lowercase()).or_insert((id, name));
        }
    }

    let mut programs = HashMap::new();
    for (program, id, name) in [
        ("claude", "program:claude", "Claude"),
        ("codex", "program:codex", "Codex"),
    ] {
        if let std::collections::hash_map::Entry::Vacant(entry) = names.entry(program.into()) {
            entry.insert((id, name));
            programs.insert(id, program);
        }
    }

    // Where the text after each `@` that starts a word begins.
    let starts: Vec<usize> = text
        .match_indices('@')
        .filter(|(at, _)| text[..*at].chars().next_back().is_none_or(js_space))
        .map(|(at, _)| at + 1)
        .collect();
    for &start in &starts {
        let tail = &text[start..];
        let program_end = tail
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(tail.len());
        let Some(discipline) = tail[program_end..].strip_prefix('/') else {
            continue;
        };
        let end = discipline
            .find(|c| !discipline_char(c))
            .unwrap_or(discipline.len());
        if end == 0 {
            continue;
        }
        let program = tail[..program_end].to_lowercase();
        if let Some(entry) = names
            .get(&program)
            .copied()
            .filter(|entry| programs.contains_key(entry.0))
        {
            names
                .entry(tail[..program_end + 1 + end].to_lowercase())
                .or_insert(entry);
        }
    }

    let mut names: Vec<_> = names
        .into_iter()
        .map(|(key, entry)| (key.chars().count(), key, entry))
        .collect();
    names.sort_unstable_by(|a, b| b.0.cmp(&a.0));

    let mut seen = HashSet::new();
    for &start in &starts {
        if seen.len() == MAX_MENTIONS_PER_MESSAGE {
            break;
        }
        let tail = &text[start..];
        let Some((id, name, source)) = names.iter().find_map(|&(length, ref key, (id, name))| {
            let mut remaining = length;
            let end = tail
                .char_indices()
                .find(|&(_, c)| {
                    if remaining == 0 {
                        return true;
                    }
                    remaining = remaining.saturating_sub(c.to_lowercase().count());
                    false
                })
                .map_or(tail.len(), |c| c.0);
            let (source, rest) = tail.split_at(end);
            // Only Latin letters and digits join on to a name: other scripts often write the
            // next word without a space.
            if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            (source.to_lowercase() == *key).then_some((id, name, source))
        }) else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }

        if let Some(&program) = programs.get(id) {
            let discipline = source
                .split('/')
                .nth(1)
                .filter(|part| !part.is_empty())
                .map(str::to_lowercase);
            result
                .programs
                .push((result.refs.len(), program.to_owned(), discipline));
        } else if id != sender {
            result.mentioned.push(id.to_owned());
        }
        result.refs.push(json!({
            "kind": "mention",
            "identityId": id,
            "displayName": name,
            "sourceText": format!("@{source}"),
        }));
    }
}

fn discipline_char(c: char) -> bool {
    c == '_' || c == '-' || c.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_handles_before_names_and_prefers_members() {
        let users = [
            ("aaa", "Nova", false),
            ("zzz", "NOVA", false),
            ("vip", "aaa", false),
            ("run-1", "Long Run", true),
        ];
        let result = resolve(
            "@Nova @AAA @zzz @Long Run @run-1",
            &[],
            &["zzz".into(), "vip".into()],
            "sender",
            &users,
            false,
        );
        assert_eq!(result.mentioned, ["zzz", "aaa", "run-1"]);
        assert_eq!(result.added, ["aaa", "run-1"]);
        assert_eq!(
            result.refs[0],
            json!({
                "kind":"mention","identityId":"zzz","displayName":"NOVA","sourceText":"@Nova"
            })
        );
    }

    #[test]
    fn preserves_program_ref_indices_and_respects_named_aliases() {
        let existing = [json!({"kind":"link"})];
        let users = [("person", "Codex/Research", false)];
        let result = resolve(
            "cc @CLAUDE/Équipe-Ⅳ @claude @codex/research @codex/dev",
            &existing,
            &[],
            "sender",
            &users,
            false,
        );
        assert_eq!(result.refs[0], existing[0]);
        assert_eq!(result.refs[1]["sourceText"], "@CLAUDE/Équipe-Ⅳ");
        assert_eq!(result.refs[2]["identityId"], "person");
        assert_eq!(
            result.programs,
            [
                (1, "claude".into(), Some("équipe-ⅳ".into())),
                (3, "codex".into(), Some("dev".into())),
            ]
        );
    }

    #[test]
    fn an_agent_named_after_a_program_is_mentioned_instead_of_it() {
        let users = [("agent", "Claude", false)];
        for text in ["@claude", "@claude/design"] {
            let result = resolve(text, &[], &[], "sender", &users, false);
            assert_eq!(result.mentioned, ["agent"]);
            assert!(result.programs.is_empty());
        }
    }

    #[test]
    fn a_mention_starts_a_word_and_takes_the_longest_name() {
        let people = [
            ("nova-id", "Nova", false),
            ("assistant", "Founder's Assistant", false),
            ("team", "My Team", false),
            ("agent", "My Team Agent", false),
        ];
        for (text, expected) in [
            ("", vec![]),
            ("hi @Novak @Nova_ a@nova.io @UnknownPerson", vec![]),
            ("@Novaé", vec![("nova-id", "@Nova")]),
            ("@Nova's plan looks good", vec![("nova-id", "@Nova")]),
            (
                "cc @Founder's Assistant please look",
                vec![("assistant", "@Founder's Assistant")],
            ),
            (
                "cc @My Team Agent, thanks",
                vec![("agent", "@My Team Agent")],
            ),
            (
                "@MY TEAM AGENT and @Nova @nova",
                vec![("agent", "@MY TEAM AGENT"), ("nova-id", "@Nova")],
            ),
        ] {
            let result = resolve(text, &[], &[], "sender", &people, false);
            let refs: Vec<_> = result
                .refs
                .iter()
                .map(|r| {
                    (
                        r["identityId"].as_str().unwrap(),
                        r["sourceText"].as_str().unwrap(),
                    )
                })
                .collect();
            assert_eq!(refs, expected, "{text}");
        }
        assert!(
            resolve("@Alice", &[], &[], "sender", &[], false)
                .refs
                .is_empty()
        );
        let users = [
            ("short", "Maya", false),
            ("long", "Maya 🚀", false),
            ("dot", "İ", false),
            ("greek", "ΟΣ", false),
        ];
        let result = resolve(
            "x@Maya @Maya_ \u{0085}@Maya \u{feff}@MAYA 🚀! @İ @i\u{307} @ΟΣé",
            &[],
            &[],
            "sender",
            &users,
            false,
        );
        assert_eq!(result.mentioned, ["long", "dot", "greek"]);
        assert_eq!(result.refs[0]["sourceText"], "@MAYA 🚀");
        assert_eq!(result.refs[1]["sourceText"], "@İ");
        assert_eq!(result.refs[2]["sourceText"], "@ΟΣ");
    }

    #[test]
    fn a_program_discipline_is_one_word_in_any_script() {
        for (text, source, discipline) in [
            ("@claude/design", "@claude/design", Some("design")),
            ("@CLAUDE/Équipe-2", "@CLAUDE/Équipe-2", Some("équipe-2")),
            ("@claude/a/b", "@claude/a", Some("a")),
            ("@claude/", "@claude", None),
            ("@claude-foo", "@claude", None),
        ] {
            let result = resolve(text, &[], &[], "me", &[], false);
            assert_eq!(
                result.programs,
                [(0, "claude".into(), discipline.map(str::to_owned))]
            );
            assert_eq!(result.refs[0]["identityId"], "program:claude");
            assert_eq!(result.refs[0]["sourceText"], source);
            assert!(result.mentioned.is_empty());
        }
        let unknown = resolve("@unknown/design", &[], &[], "me", &[], false);
        assert!(unknown.programs.is_empty() && unknown.mentioned.is_empty());
        let result = resolve("@codex/क\u{093f}त", &[], &[], "sender", &[], false);
        assert_eq!(result.refs[0]["sourceText"], "@codex/क\u{093f}त");
    }

    #[test]
    fn names_of_any_script_are_mentioned() {
        for name in [
            "प्रिया शर्मा",
            "สมชาย ใจดี",
            "مُحَمَّد عَلِيّ",
            "Jose\u{301} Nun\u{303}ez",
            "Andrée",
            "王小明",
            "Mary Ann Smith",
            "Agent 007",
            "Jean-Luc",
            "Rocket 🚀 Team 👨‍👩‍👧",
        ] {
            let users = [("them", name, false)];
            for text in [format!("@{name}"), format!("cc @{name}, see this")] {
                let result = resolve(&text, &[], &[], "me", &users, false);
                assert_eq!(result.mentioned, ["them"], "{text}");
                assert_eq!(result.refs[0]["sourceText"], format!("@{name}"), "{text}");
            }
        }
    }

    #[test]
    fn sorts_colliding_ids_with_locale_order() {
        let users = [("B", "Same", false), ("ä", "Same", false)];
        let result = resolve("@same", &[], &[], "sender", &users, false);
        assert_eq!(result.mentioned, ["ä"]);
    }

    #[test]
    fn explicit_refs_preserve_duplicates_and_skip_the_sender() {
        let existing = [
            json!({"kind":"mention","identityId":"outside"}),
            json!({"kind":"mention","identityId":"member"}),
            json!({"kind":"mention","identityId":"sender"}),
            json!({"kind":"mention","identityId":"outside"}),
        ];
        let result = resolve(
            "@claude",
            &existing,
            &["member".into()],
            "sender",
            &[],
            true,
        );
        assert_eq!(result.refs, existing);
        assert!(result.programs.is_empty());
        assert_eq!(result.mentioned, ["outside", "member", "outside"]);
        assert_eq!(result.added, ["outside", "outside"]);
    }

    #[test]
    fn limits_new_refs_and_keeps_a_self_mention() {
        let users: Vec<_> = (0..25)
            .map(|index| (format!("u{index}"), format!("User {index}")))
            .collect();
        let users: Vec<_> = users
            .iter()
            .map(|(id, name)| (id.as_str(), name.as_str(), false))
            .collect();
        for count in [21, 25] {
            let text = (0..count)
                .map(|index| format!("@u{index} "))
                .collect::<String>();
            let result = resolve(&text, &[], &[], "u0", &users, false);
            assert_eq!(result.refs.len(), 20);
            assert_eq!(result.refs[0]["identityId"], "u0");
            assert_eq!(result.mentioned.len(), 19);
            assert_eq!(result.added.last().unwrap(), "u19");
        }
    }

    #[test]
    fn a_name_whose_small_letters_are_longer_is_found() {
        let users = [("dot", "İ", false)];
        let direct = resolve("@İ", &[], &[], "sender", &users, false);
        assert_eq!(direct.mentioned, ["dot"]);
        assert_eq!(direct.added, ["dot"]);
        assert_eq!(
            direct.refs,
            [json!({
                "kind":"mention","identityId":"dot","displayName":"İ","sourceText":"@İ"
            })]
        );

        let program = resolve("@claude/İ", &[], &[], "sender", &[], false);
        assert_eq!(
            program.programs,
            [(0, "claude".into(), Some("i\u{307}".into()))]
        );
        assert_eq!(program.refs[0]["sourceText"], "@claude/İ");
    }
}
