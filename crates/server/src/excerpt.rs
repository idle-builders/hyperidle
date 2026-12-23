const AROUND: usize = 60;
const SPACE: u16 = b' ' as u16;

fn is_js_whitespace(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'..='\u{000d}'
            | ' '
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'..='\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// Removes ECMAScript whitespace and line terminators from both ends.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// Returns plain text around the first case-insensitive literal match.
pub fn excerpt(text: &str, query: &str) -> Option<String> {
    let mut stripped = String::new();
    for ch in text
        .chars()
        .filter(|ch| !matches!(ch, '#' | '*' | '`' | '>'))
    {
        if is_js_whitespace(ch) {
            if !stripped.is_empty() && !stripped.ends_with(' ') {
                stripped.push(' ');
            }
        } else {
            stripped.push(ch);
        }
    }
    let stripped = stripped.trim_end_matches(' ');
    let needle = query.to_lowercase();
    let (plain, lowercase, byte_offset) = {
        let lower = stripped.to_lowercase();
        if let Some(offset) = lower.find(&needle) {
            (stripped, lower, offset)
        } else {
            // Preserve literal matches such as #42 when stripping Markdown removes the query.
            let lower = text.to_lowercase();
            let offset = lower.find(&needle)?;
            (text, lower, offset)
        }
    };
    // JavaScript uses the offset in the lowercased text to slice the original.
    let at = lowercase[..byte_offset].encode_utf16().count();
    let plain: Vec<u16> = plain.encode_utf16().collect();
    let mut start = at.saturating_sub(AROUND);
    let mut end = plain.len().min(at + query.encode_utf16().count() + AROUND);

    if start > 0
        && let Some(tail) = plain.get(start..)
        && let Some(space) = tail.iter().position(|&unit| unit == SPACE)
    {
        start += space + 1;
    }
    if end < plain.len()
        && let Some(space) = plain[..=end].iter().rposition(|&unit| unit == SPACE)
        && space > at
    {
        end = space;
    }

    let slice = String::from_utf16_lossy(plain.get(start..end).unwrap_or_default());
    let prefix = if start > 0 { "…" } else { "" };
    let suffix = if end < plain.len() { "…" } else { "" };
    Some(format!("{prefix}{}{suffix}", trim(&slice)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_literal_queries_in_plain_text() {
        for (text, query, expected) in [
            (
                "\u{feff}## Trials\u{a0}\u{2028}> **Every** plan starts with a `trial`.\u{3000}",
                "PLAN",
                Some("Trials Every plan starts with a trial."),
            ),
            ("literal a.b and axb", "a.b", Some("literal a.b and axb")),
            ("literal axb", "a.b", None),
            ("**tr**ial", "**tr**", Some("**tr**ial")),
            ("Follow-up #42", "#42", Some("Follow-up #42")),
            ("Decode <&> entities", "<&>", Some("Decode <&> entities")),
            ("two  spaces", "  ", Some("two  spaces")),
            ("###", "", Some("")),
            ("ΟΣ", "ος", Some("ΟΣ")),
        ] {
            assert_eq!(excerpt(text, query).as_deref(), expected);
        }
    }

    #[test]
    fn clips_at_word_boundaries_like_javascript() {
        let text = format!(
            "{}the trial ends here {}",
            "word ".repeat(30),
            "more ".repeat(30)
        );
        let expected = format!(
            "…{}the trial ends here {}…",
            "word ".repeat(11),
            " more".repeat(10).trim_start()
        );
        assert_eq!(excerpt(&text, "trial"), Some(expected));

        let text = format!("{}hit{} tail", "x".repeat(70), "y".repeat(80));
        assert_eq!(excerpt(&text, "hit").as_deref(), Some("……"));
    }

    #[test]
    fn uses_utf16_offsets_and_handles_split_surrogates() {
        let text = format!("{}Hit{}", "😀".repeat(40), "😀".repeat(40));
        let expected = format!("…{}Hit{}…", "😀".repeat(30), "😀".repeat(30));
        assert_eq!(excerpt(&text, "hit"), Some(expected));

        let word = "x".repeat(59);
        let text = format!("😀{word}hit{word}😀");
        assert_eq!(excerpt(&text, "hit"), Some(format!("…�{word}hit{word}�…")));

        let text = format!("{}HIT", "İ".repeat(65));
        assert_eq!(excerpt(&text, "hit").as_deref(), Some("…"));
    }

    #[test]
    fn trims_ecmascript_whitespace() {
        assert_eq!(trim("\u{feff}\u{1680}\u{2029}text\u{202f}\u{2007}"), "text");
        assert_eq!(
            trim(" \u{85}\u{180e}text\u{200b} "),
            "\u{85}\u{180e}text\u{200b}"
        );
        assert_eq!(trim("\t\r\n\u{b}\u{c}"), "");
    }
}
