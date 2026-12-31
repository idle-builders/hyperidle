//! What an app says about itself, read from its page without running it, and the
//! line a conversation shows of its last message.
use serde_json::Value;

pub fn title(html: &str) -> Option<String> {
    title_in(html, &html.to_ascii_lowercase())
}

/// What the page says it is, else its title.
pub fn summary(html: &str) -> Option<String> {
    let folded = html.to_ascii_lowercase();
    description(html, &folded).or_else(|| title_in(html, &folded))
}

/// The title and the summary of one page.
pub fn about(html: &str) -> (Option<String>, Option<String>) {
    let folded = html.to_ascii_lowercase();
    let title = title_in(html, &folded);
    let summary = description(html, &folded).or_else(|| title.clone());
    (title, summary)
}

fn title_in(html: &str, folded: &str) -> Option<String> {
    let opening = folded.find("<title")?;
    let start = opening + folded[opening..].find('>')? + 1;
    let end = start + folded[start..].find("</title>")?;
    let title = decode(&html[start..end]);
    (!title.is_empty()).then_some(title)
}

fn description(html: &str, folded: &str) -> Option<String> {
    let mut cursor = 0;
    while let Some(offset) = folded[cursor..].find("<meta") {
        let start = cursor + offset;
        cursor = start + "<meta".len();
        if folded
            .as_bytes()
            .get(cursor)
            .is_some_and(|&byte| word(byte))
        {
            continue;
        }
        let Some(end) = folded[cursor..].find('>').map(|offset| cursor + offset) else {
            break;
        };
        let tag = &html[start..end];
        let folded_tag = &folded[start..end];
        cursor = end + 1;

        let description = quoted_values(tag, folded_tag, "name").any(|(_, value)| {
            value.get(.."description".len()).is_some_and(|name| {
                name.eq_ignore_ascii_case("description")
                    && matches!(value.as_bytes().get(name.len()), Some(b'\'' | b'"'))
            })
        });
        if !description {
            continue;
        }

        let content = quoted_values(tag, folded_tag, "content").find_map(|(quote, value)| {
            let end = value.find([quote, '\n', '\r', '\u{2028}', '\u{2029}'])?;
            value[end..].starts_with(quote).then_some(&value[..end])
        });
        if let Some(content) = content.filter(|value| !value.is_empty()) {
            return Some(decode(content));
        }
    }
    None
}

fn word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn space(ch: char) -> bool {
    matches!(ch, '\t'..='\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

fn quoted_values<'a>(
    tag: &'a str,
    folded: &'a str,
    name: &'a str,
) -> impl Iterator<Item = (char, &'a str)> {
    folded.match_indices(name).filter_map(move |(offset, _)| {
        if offset > 0 && word(folded.as_bytes()[offset - 1]) {
            return None;
        }
        let value = tag[offset + name.len()..]
            .trim_start_matches(space)
            .strip_prefix('=')?
            .trim_start_matches(space);
        let quote = value.chars().next()?;
        matches!(quote, '\'' | '"').then(|| (quote, &value[1..]))
    })
}

fn decode(text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('&') {
        decoded.push_str(before);
        let entity = [
            ("amp;", '&'),
            ("lt;", '<'),
            ("gt;", '>'),
            ("quot;", '"'),
            ("#39;", '\''),
        ]
        .into_iter()
        .find_map(|(suffix, ch)| after.strip_prefix(suffix).map(|tail| (ch, tail)));
        let (ch, tail) = entity.unwrap_or(('&', after));
        decoded.push(ch);
        rest = tail;
    }
    decoded.push_str(rest);
    decoded.trim_matches(space).to_owned()
}

pub fn preview(raw: &str, viewer: &str) -> (Option<String>, bool) {
    let Ok(payload) = serde_json::from_str::<Value>(raw) else {
        return (None, false);
    };
    if payload["format"].as_str() == Some("html") {
        let html = js_text(&payload["text"]);
        let label =
            title(&html).map_or_else(|| "An app".to_owned(), |title| format!("App: {title}"));
        return (Some(label), false);
    }

    let mut mentions = false;
    match &payload["refs"] {
        Value::Null => {}
        Value::Array(refs) => {
            for reference in refs {
                if reference.is_null() {
                    return (None, false);
                }
                if reference["kind"].as_str() == Some("mention")
                    && reference["identityId"].as_str() == Some(viewer)
                {
                    mentions = true;
                    break;
                }
            }
        }
        _ => return (None, false),
    }

    let text = ["text", "title", "option"]
        .into_iter()
        .map(|field| &payload[field])
        .find(|value| !value.is_null());
    let label = if let Some(text) = text {
        text.as_str().map(str::to_owned)
    } else {
        match payload["decision"].as_str() {
            Some("approve") => Some("Approved".to_owned()),
            Some("reject") => Some(format!("Rejected: {}", js_text(&payload["note"]))),
            _ => None,
        }
    };
    (label, mentions)
}

// Coerces a JSON value the way JS `String(value ?? "")` / `RegExp.exec(value ?? "")` does.
fn js_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(items) => items.iter().map(js_text).collect::<Vec<_>>().join(","),
        Value::Object(_) => "[object Object]".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int.to_string()
            } else if let Some(uint) = number.as_u64() {
                uint.to_string()
            } else if let Some(float) = number.as_f64() {
                if float == 0.0 {
                    "0".to_owned()
                } else if float.fract() == 0.0 && float.abs() < 1e21 {
                    format!("{float:.0}")
                } else {
                    float.to_string()
                }
            } else {
                number.to_string()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_first_title_as_text_and_decodes_once() {
        assert_eq!(title("<p>hi</p>"), None);
        assert_eq!(
            title("<title>Trial &amp; price</title>").as_deref(),
            Some("Trial & price")
        );
        assert_eq!(
            title("<script>ignored()</script><TiTle id='x'>\u{feff}A\n&amp;lt; &quot;x&quot; &#39;y&#39; &lt; &gt;</tItLe><title>B</title>").as_deref(),
            Some("A\n&lt; \"x\" 'y' < >"),
        );
        assert_eq!(title("<title> </title><title>Second</title>"), None);
        assert_eq!(title("<title>Missing close"), None);
    }

    #[test]
    fn prefers_first_nonempty_description_capture() {
        for (html, expected) in [
            ("<p>hi</p>", None),
            ("<title>Trial calculator</title>", Some("Trial calculator")),
            (
                "<meta content='Days left in a trial' name='description'>",
                Some("Days left in a trial"),
            ),
            (
                r#"<title>Calc</title><meta name="description" content="Prices &amp; seats">"#,
                Some("Prices & seats"),
            ),
            (
                r#"<head><meta name="description" content="Seats and plan to a monthly price"></head>"#,
                Some("Seats and plan to a monthly price"),
            ),
        ] {
            assert_eq!(summary(html).as_deref(), expected, "{html}");
            assert_eq!(about(html), (title(html), summary(html)), "{html}");
        }
        assert_eq!(
            summary("<metadata name='description' content='skip'><META content=''><meta content=' Read &amp; write ' NAME=\"Description'><title>Fallback</title>").as_deref(),
            Some("Read & write"),
        );
        assert_eq!(
            summary("<meta name='description' content=' '/><title>Fallback</title>"),
            Some(String::new())
        );
        assert_eq!(
            summary("<meta name='description' content='a\nb'><title>Fallback</title>").as_deref(),
            Some("Fallback")
        );
        assert_eq!(
            summary("<meta name='description' content='' content='Second'><title>Fallback</title>")
                .as_deref(),
            Some("Fallback")
        );
        assert_eq!(
            summary(
                "<meta name='description' content='a\nb' content='Second'><title>Fallback</title>"
            )
            .as_deref(),
            Some("Second")
        );
        assert_eq!(
            summary("<meta-x name=\"description' content='Mixed'></meta-x>").as_deref(),
            Some("Mixed")
        );
        assert_eq!(
            summary("<meta éname='description' écontent='Unicode boundary'>").as_deref(),
            Some("Unicode boundary")
        );
    }

    #[test]
    fn masks_html_and_ignores_its_refs() {
        assert_eq!(
            preview(
                r#"{"format":"html","text":"<title>Board</title>","refs":[{"kind":"mention","identityId":"me"}]}"#,
                "me"
            ),
            (Some("App: Board".into()), false),
        );
        assert_eq!(
            preview(r#"{"format":"html","text":"<body>Secret</body>"}"#, "me"),
            (Some("An app".into()), false)
        );
        assert_eq!(
            preview(r#"{"format":"html","text":123}"#, "me"),
            (Some("An app".into()), false)
        );
        assert_eq!(
            preview(r#"{"format":"html","text":["<title>Board</title>"]}"#, "me"),
            (Some("App: Board".into()), false)
        );
        assert_eq!(
            preview(
                r#"{"format":"html","text":"<title>Board</title>","refs":123}"#,
                "me"
            ),
            (Some("App: Board".into()), false)
        );
    }

    #[test]
    fn previews_what_is_stored_of_a_redacted_message() {
        assert_eq!(
            preview(
                r#"{"text":"secret","redacted":true,"refs":[{"kind":"mention","identityId":"me"}]}"#,
                "me"
            ),
            (Some("secret".into()), true)
        );
        assert_eq!(
            preview(
                r#"{"text":"visible","redacted":false,"refs":[{"kind":"mention","identityId":"me"}]}"#,
                "me"
            ),
            (Some("visible".into()), true)
        );
        assert_eq!(
            preview(r#"{"text":"visible","redacted":"true"}"#, "me"),
            (Some("visible".into()), false)
        );
    }

    #[test]
    fn uses_nullish_precedence_and_exact_mentions() {
        assert_eq!(
            preview(
                r#"{"text":"","title":"Fallback","refs":[{"kind":"other","identityId":"me"},{"kind":"mention","identityId":"me"},null]}"#,
                "me"
            ),
            (Some(String::new()), true),
        );
        assert_eq!(
            preview(
                r#"{"text":null,"title":"Title","option":"Option","decision":"approve"}"#,
                "me"
            ),
            (Some("Title".into()), false)
        );
        assert_eq!(
            preview(r#"{"option":"Option","decision":"approve"}"#, "me"),
            (Some("Option".into()), false)
        );
        assert_eq!(
            preview(r#"{"decision":"approve"}"#, "me"),
            (Some("Approved".into()), false)
        );
        assert_eq!(
            preview(r#"{"decision":"reject","note":"Retry"}"#, "me"),
            (Some("Rejected: Retry".into()), false)
        );
        assert_eq!(
            preview(r#"{"decision":"reject","note":-0}"#, "me"),
            (Some("Rejected: 0".into()), false)
        );
        assert_eq!(
            preview(r#"{"decision":"reject","note":1.0}"#, "me"),
            (Some("Rejected: 1".into()), false)
        );
        assert_eq!(
            preview(r#"{"decision":"reject","note":1e2}"#, "me"),
            (Some("Rejected: 100".into()), false)
        );
        assert_eq!(
            preview(r#"{"decision":"reject"}"#, "me"),
            (Some("Rejected: ".into()), false)
        );
        assert_eq!(
            preview(
                r#"{"text":"Hi","refs":[{"kind":"mention","identityId":"other"}]}"#,
                "me"
            ),
            (Some("Hi".into()), false)
        );
        assert_eq!(
            preview(
                r#"{"text":"Hi","refs":[null,{"kind":"mention","identityId":"me"}]}"#,
                "me"
            ),
            (None, false)
        );
        assert_eq!(preview(r#"{"text":"Hi","refs":{}}"#, "me"), (None, false));
        assert_eq!(preview("{", "me"), (None, false));
    }
}
