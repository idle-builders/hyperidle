use icu_collator::Collator;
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
    users: &[Value],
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
    users: &[Value],
    members: &HashSet<&str>,
    sender: &str,
    result: &mut Mentions,
) {
    let mut pool: Vec<_> = users
        .iter()
        .filter(|user| user["role"] != "system")
        .filter_map(|user| {
            Some((
                user["id"].as_str()?,
                user["name"].as_str()?,
                user["run"] == true,
            ))
        })
        .collect();
    let collator = Collator::try_new(Default::default(), Default::default())
        .expect("compiled collation data supports the default locale");
    pool.sort_by(|a, b| {
        members
            .contains(b.0)
            .cmp(&members.contains(a.0))
            .then_with(|| collator.compare(a.0, b.0))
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

    for (offset, _) in text.match_indices('@').filter(|(offset, _)| {
        text[..*offset]
            .chars()
            .next_back()
            .is_none_or(js_whitespace)
    }) {
        let tail = &text[offset + 1..];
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
        .map(|(key, entry)| (key.encode_utf16().count(), key, entry))
        .collect();
    names.sort_unstable_by(|a, b| b.0.cmp(&a.0));

    // JavaScript slices by UTF-16 length before lowercasing the candidate.
    let text: Vec<_> = text.encode_utf16().collect();
    let mut seen = HashSet::new();
    for (at, &unit) in text.iter().enumerate() {
        if seen.len() == MAX_MENTIONS_PER_MESSAGE {
            break;
        }
        if unit != u16::from(b'@')
            || (at > 0 && !char::from_u32(text[at - 1].into()).is_some_and(js_whitespace))
        {
            continue;
        }
        let tail = &text[at + 1..];
        let Some((id, name, source)) = names.iter().find_map(|&(length, ref key, (id, name))| {
            if tail.get(length).is_some_and(|&unit| ascii_word(unit)) {
                return None;
            }
            let source = String::from_utf16(&tail[..length.min(tail.len())]).ok()?;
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

fn ascii_word(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

fn js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn discipline_char(c: char) -> bool {
    c == '_' || c == '-' || c.is_numeric() || (c.is_alphabetic() && !other_alphabetic(c))
}

// Unicode 17 Alphabetic minus Letter and Number, coalesced into inclusive
// ranges. The TypeScript discipline pattern excludes these marks and symbols.
fn other_alphabetic(c: char) -> bool {
    #[rustfmt::skip]
    const RANGES: &[(u32, u32)] = &[
        (0x345, 0x345), (0x363, 0x36f), (0x5b0, 0x5bd), (0x5bf, 0x5bf),
        (0x5c1, 0x5c2), (0x5c4, 0x5c5), (0x5c7, 0x5c7), (0x610, 0x61a),
        (0x64b, 0x657), (0x659, 0x65f), (0x670, 0x670), (0x6d6, 0x6dc),
        (0x6e1, 0x6e4), (0x6e7, 0x6e8), (0x6ed, 0x6ed), (0x711, 0x711),
        (0x730, 0x73f), (0x7a6, 0x7b0), (0x816, 0x817), (0x81b, 0x823),
        (0x825, 0x827), (0x829, 0x82c), (0x897, 0x897), (0x8d4, 0x8df),
        (0x8e3, 0x8e9), (0x8f0, 0x903), (0x93a, 0x93b), (0x93e, 0x94c),
        (0x94e, 0x94f), (0x955, 0x957), (0x962, 0x963), (0x981, 0x983),
        (0x9be, 0x9c4), (0x9c7, 0x9c8), (0x9cb, 0x9cc), (0x9d7, 0x9d7),
        (0x9e2, 0x9e3), (0xa01, 0xa03), (0xa3e, 0xa42), (0xa47, 0xa48),
        (0xa4b, 0xa4c), (0xa51, 0xa51), (0xa70, 0xa71), (0xa75, 0xa75),
        (0xa81, 0xa83), (0xabe, 0xac5), (0xac7, 0xac9), (0xacb, 0xacc),
        (0xae2, 0xae3), (0xafa, 0xafc), (0xb01, 0xb03), (0xb3e, 0xb44),
        (0xb47, 0xb48), (0xb4b, 0xb4c), (0xb56, 0xb57), (0xb62, 0xb63),
        (0xb82, 0xb82), (0xbbe, 0xbc2), (0xbc6, 0xbc8), (0xbca, 0xbcc),
        (0xbd7, 0xbd7), (0xc00, 0xc04), (0xc3e, 0xc44), (0xc46, 0xc48),
        (0xc4a, 0xc4c), (0xc55, 0xc56), (0xc62, 0xc63), (0xc81, 0xc83),
        (0xcbe, 0xcc4), (0xcc6, 0xcc8), (0xcca, 0xccc), (0xcd5, 0xcd6),
        (0xce2, 0xce3), (0xcf3, 0xcf3), (0xd00, 0xd03), (0xd3e, 0xd44),
        (0xd46, 0xd48), (0xd4a, 0xd4c), (0xd57, 0xd57), (0xd62, 0xd63),
        (0xd81, 0xd83), (0xdcf, 0xdd4), (0xdd6, 0xdd6), (0xdd8, 0xddf),
        (0xdf2, 0xdf3), (0xe31, 0xe31), (0xe34, 0xe3a), (0xe4d, 0xe4d),
        (0xeb1, 0xeb1), (0xeb4, 0xeb9), (0xebb, 0xebc), (0xecd, 0xecd),
        (0xf71, 0xf83), (0xf8d, 0xf97), (0xf99, 0xfbc), (0x102b, 0x1036),
        (0x1038, 0x1038), (0x103b, 0x103e), (0x1056, 0x1059), (0x105e, 0x1060),
        (0x1062, 0x1064), (0x1067, 0x106d), (0x1071, 0x1074), (0x1082, 0x108d),
        (0x108f, 0x108f), (0x109a, 0x109d), (0x1712, 0x1713), (0x1732, 0x1733),
        (0x1752, 0x1753), (0x1772, 0x1773), (0x17b6, 0x17c8), (0x1885, 0x1886),
        (0x18a9, 0x18a9), (0x1920, 0x192b), (0x1930, 0x1938), (0x1a17, 0x1a1b),
        (0x1a55, 0x1a5e), (0x1a61, 0x1a74), (0x1abf, 0x1ac0), (0x1acc, 0x1ace),
        (0x1b00, 0x1b04), (0x1b35, 0x1b43), (0x1b80, 0x1b82), (0x1ba1, 0x1ba9),
        (0x1bac, 0x1bad), (0x1be7, 0x1bf1), (0x1c24, 0x1c36), (0x1dd3, 0x1df4),
        (0x24b6, 0x24e9), (0x2de0, 0x2dff), (0xa674, 0xa67b), (0xa69e, 0xa69f),
        (0xa802, 0xa802), (0xa80b, 0xa80b), (0xa823, 0xa827), (0xa880, 0xa881),
        (0xa8b4, 0xa8c3), (0xa8c5, 0xa8c5), (0xa8ff, 0xa8ff), (0xa926, 0xa92a),
        (0xa947, 0xa952), (0xa980, 0xa983), (0xa9b4, 0xa9bf), (0xa9e5, 0xa9e5),
        (0xaa29, 0xaa36), (0xaa43, 0xaa43), (0xaa4c, 0xaa4d), (0xaa7b, 0xaa7d),
        (0xaab0, 0xaab0), (0xaab2, 0xaab4), (0xaab7, 0xaab8), (0xaabe, 0xaabe),
        (0xaaeb, 0xaaef), (0xaaf5, 0xaaf5), (0xabe3, 0xabea), (0xfb1e, 0xfb1e),
        (0x10376, 0x1037a), (0x10a01, 0x10a03), (0x10a05, 0x10a06), (0x10a0c, 0x10a0f),
        (0x10d24, 0x10d27), (0x10d69, 0x10d69), (0x10eab, 0x10eac), (0x10efa, 0x10efc),
        (0x11000, 0x11002), (0x11038, 0x11045), (0x11073, 0x11074), (0x11080, 0x11082),
        (0x110b0, 0x110b8), (0x110c2, 0x110c2), (0x11100, 0x11102), (0x11127, 0x11132),
        (0x11145, 0x11146), (0x11180, 0x11182), (0x111b3, 0x111bf), (0x111ce, 0x111cf),
        (0x1122c, 0x11234), (0x11237, 0x11237), (0x1123e, 0x1123e), (0x11241, 0x11241),
        (0x112df, 0x112e8), (0x11300, 0x11303), (0x1133e, 0x11344), (0x11347, 0x11348),
        (0x1134b, 0x1134c), (0x11357, 0x11357), (0x11362, 0x11363), (0x113b8, 0x113c0),
        (0x113c2, 0x113c2), (0x113c5, 0x113c5), (0x113c7, 0x113ca), (0x113cc, 0x113cd),
        (0x11435, 0x11441), (0x11443, 0x11445), (0x114b0, 0x114c1), (0x115af, 0x115b5),
        (0x115b8, 0x115be), (0x115dc, 0x115dd), (0x11630, 0x1163e), (0x11640, 0x11640),
        (0x116ab, 0x116b5), (0x1171d, 0x1172a), (0x1182c, 0x11838), (0x11930, 0x11935),
        (0x11937, 0x11938), (0x1193b, 0x1193c), (0x11940, 0x11940), (0x11942, 0x11942),
        (0x119d1, 0x119d7), (0x119da, 0x119df), (0x119e4, 0x119e4), (0x11a01, 0x11a0a),
        (0x11a35, 0x11a39), (0x11a3b, 0x11a3e), (0x11a51, 0x11a5b), (0x11a8a, 0x11a97),
        (0x11b60, 0x11b67), (0x11c2f, 0x11c36), (0x11c38, 0x11c3e), (0x11c92, 0x11ca7),
        (0x11ca9, 0x11cb6), (0x11d31, 0x11d36), (0x11d3a, 0x11d3a), (0x11d3c, 0x11d3d),
        (0x11d3f, 0x11d41), (0x11d43, 0x11d43), (0x11d47, 0x11d47), (0x11d8a, 0x11d8e),
        (0x11d90, 0x11d91), (0x11d93, 0x11d96), (0x11ef3, 0x11ef6), (0x11f00, 0x11f01),
        (0x11f03, 0x11f03), (0x11f34, 0x11f3a), (0x11f3e, 0x11f40), (0x1611e, 0x1612e),
        (0x16f4f, 0x16f4f), (0x16f51, 0x16f87), (0x16f8f, 0x16f92), (0x16ff0, 0x16ff1),
        (0x1bc9e, 0x1bc9e), (0x1e000, 0x1e006), (0x1e008, 0x1e018), (0x1e01b, 0x1e021),
        (0x1e023, 0x1e024), (0x1e026, 0x1e02a), (0x1e08f, 0x1e08f), (0x1e6e3, 0x1e6e3),
        (0x1e6e6, 0x1e6e6), (0x1e6ee, 0x1e6ef), (0x1e6f5, 0x1e6f5), (0x1e947, 0x1e947),
        (0x1f130, 0x1f149), (0x1f150, 0x1f169), (0x1f170, 0x1f189),
    ];
    let code = u32::from(c);
    let index = RANGES.partition_point(|&(_, end)| end < code);
    RANGES.get(index).is_some_and(|&(start, _)| start <= code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_handles_before_names_and_prefers_members() {
        let users = [
            json!({"id":"aaa","name":"Nova"}),
            json!({"id":"zzz","name":"NOVA"}),
            json!({"id":"vip","name":"aaa"}),
            json!({"id":"run-1","name":"Long Run","run":true}),
            json!({"id":"hidden","name":"Invisible","role":"system"}),
        ];
        let result = resolve(
            "@Nova @AAA @zzz @Long Run @run-1 @hidden",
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
        let users = [json!({"id":"person","name":"Codex/Research"})];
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
        let users = [json!({"id":"agent","name":"Claude"})];
        for text in ["@claude", "@claude/design"] {
            let result = resolve(text, &[], &[], "sender", &users, false);
            assert_eq!(result.mentioned, ["agent"]);
            assert!(result.programs.is_empty());
        }
    }

    #[test]
    fn uses_javascript_whitespace_boundaries_and_utf16_lengths() {
        let people = [
            json!({"id":"nova-id","name":"Nova"}),
            json!({"id":"assistant","name":"Founder's Assistant"}),
            json!({"id":"team","name":"My Team"}),
            json!({"id":"agent","name":"My Team Agent"}),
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
            json!({"id":"short","name":"Maya"}),
            json!({"id":"long","name":"Maya 🚀"}),
            json!({"id":"dot","name":"İ"}),
            json!({"id":"greek","name":"ΟΣ"}),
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
        assert_eq!(result.refs[1]["sourceText"], "@i\u{307}");
        assert_eq!(result.refs[2]["sourceText"], "@ΟΣ");
    }

    #[test]
    fn program_disciplines_stop_at_combining_marks() {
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
        assert_eq!(result.refs[0]["sourceText"], "@codex/क");
        assert_eq!(result.programs, [(0, "codex".into(), Some("क".into()))]);
    }

    #[test]
    fn sorts_colliding_ids_with_locale_order() {
        let users = [
            json!({"id":"B","name":"Same"}),
            json!({"id":"ä","name":"Same"}),
        ];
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
            .map(|index| json!({"id":format!("u{index}"),"name":format!("User {index}")}))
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
    fn clamps_utf16_slice_at_end_of_text_when_lowercasing_expands() {
        let users = [json!({"id":"dot","name":"İ"})];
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
