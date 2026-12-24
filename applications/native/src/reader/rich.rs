use super::*;
use rune::{Link, Span};

#[derive(Default)]
struct Message {
    body: String,
    spans: Vec<Span>,
    links: Vec<Link>,
}

fn task(href: &str) -> Option<&str> {
    href.strip_prefix("/work/").filter(|id| {
        !id.is_empty()
            && *id != "."
            && *id != ".."
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._~-".contains(&c))
    })
}

fn external(href: &str) -> bool {
    let Some(rest) = href
        .strip_prefix("https://")
        .or_else(|| href.strip_prefix("http://"))
    else {
        return false;
    };
    // A sign-in part can disguise the real host. The opener itself judges the rest, so no
    // link is drawn that it would then refuse.
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !host.contains('@') && Tx::default().open_url(href).is_ok()
}

impl Message {
    fn inline(&mut self, mut s: &str, names: &[&str], depth: usize) {
        if depth > 6 {
            self.body.push_str(s);
            return;
        }
        let typed = s;
        while !s.is_empty() {
            let start = self.body.len();
            if let Some(rest) = s.strip_prefix('[')
                && let Some((label, after)) = rest.split_once(']')
                && !label.is_empty()
                && let Some(after) = after.strip_prefix('(')
                && let Some((href, tail)) = after.split_once(')')
                && (task(href).is_some() || href == "/people/me" || external(href))
            {
                self.body.push_str(label);
                let end = self.body.len();
                let ink = Color::srgb(0x225c89);
                self.spans
                    .push(Span::new(start, end).color(ink).underline(ink));
                self.links.push(Link::new(start..end, href.to_owned()));
                s = tail;
                continue;
            }
            if let Some(name) = names.iter().find(|name| {
                s.starts_with(**name)
                    && typed[..typed.len() - s.len()]
                        .chars()
                        .next_back()
                        .is_none_or(char::is_whitespace)
                    && s[name.len()..]
                        .chars()
                        .next()
                        .is_none_or(|ch| !ch.is_ascii_alphanumeric() && ch != '_')
            }) {
                self.body.push_str(name);
                self.spans
                    .push(Span::new(start, self.body.len()).weight(650.));
                s = &s[name.len()..];
                continue;
            }
            let mark = if s.starts_with("**") {
                "**"
            } else if s.starts_with('*') {
                "*"
            } else {
                "`"
            };
            // Bold holds at least one character, which may itself be a star.
            let least = if mark == "**" {
                s[2..].chars().next().map_or(0, char::len_utf8)
            } else {
                0
            };
            if let Some(after) = s.strip_prefix(mark)
                && let Some(end) = after[least..].find(mark).map(|i| i + least)
                && let (inner, tail) = (&after[..end], &after[end + mark.len()..])
                && !inner.is_empty()
                && (mark != "*" || inner.trim() == inner)
            {
                if mark == "`" {
                    self.body.push_str(inner)
                } else {
                    self.inline(inner, names, depth + 1)
                }
                let span = Span::new(start, self.body.len());
                self.spans.push(match mark {
                    "**" => span.bold(),
                    "*" => span.italic(),
                    _ => span.mono().bg(Color::srgb(0xf3f1ec), 1.),
                });
                s = tail;
                continue;
            }
            let n = s.chars().next().unwrap().len_utf8();
            let next = s[n..].find(['[', '*', '`', '@']).map_or(s.len(), |i| n + i);
            self.body.push_str(&s[..next]);
            s = &s[next..];
        }
    }

    fn parse(raw: &str, mut names: Vec<&str>) -> Self {
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        let mut out = Self::default();
        for line in raw.split('\n').filter(|line| !line.trim().is_empty()) {
            if !out.body.is_empty() {
                out.body.push('\n')
            }
            if let Some(item) = line.strip_prefix("- ") {
                out.body.push_str("• ");
                out.inline(item, &names, 0)
            } else if let Some(quote) = line.strip_prefix("> ") {
                let (start, at) = (out.body.len(), out.spans.len());
                out.body.push_str("│ ");
                out.inline(quote, &names, 0);
                // Later spans win, so the quote goes first and its links keep their colour.
                let span = Span::new(start, out.body.len());
                out.spans
                    .insert(at, span.italic().color(Color::srgb(MUTED)));
            } else {
                out.inline(line, &names, 0)
            }
        }
        out
    }
}

pub(super) fn render(state: &State, row: &Value) -> El {
    let raw = details(row);
    let Some(payload) = row.get("payload").filter(|p| {
        string(row, "type") == Some("plain")
            && !redacted(row)
            && matches!(string(p, "format"), None | Some("markdown"))
            && string(p, "text") == Some(raw.as_str())
    }) else {
        return text(raw);
    };
    let names = payload
        .get("refs")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .filter(|r| string(r, "kind") == Some("mention"))
        .filter_map(|r| string(r, "sourceText"))
        .filter(|n| n.starts_with('@'))
        .collect();
    let message = Message::parse(&raw, names);
    let mut el = text(message.body).spans(message.spans);
    if message.links.is_empty() {
        return el;
    }
    let (Ok(session), Some(t), Some(m)) =
        (&state.status, string(row, "threadId"), string(row, "id"))
    else {
        return text(raw);
    };
    if session.user.is_empty() {
        return text(raw);
    }
    for link in message.links {
        el = el.link(link)
    }
    let (session, t, m) = (session.clone(), t.to_owned(), m.to_owned());
    el.on_link(move |s: &mut State, href, tx| {
        if s.status.as_ref().ok() != Some(&session)
            || !s.navigation.is_home()
            || s.find.active
            || s.you.open
            || s.reader.controls.open
            || s.tasks.is_open()
            || s.conversation.open
            || s.messages.is_open()
            || !s.reader.message_row(&t, &m).is_some_and(|r| {
                !redacted(r) && string(r, "deletedAt").is_none() && details(r) == raw
            })
        {
            return;
        }
        if let Some(id) = task(href) {
            if s.open_source_work(id.into(), tx) {
                s.navigation.work.from_message = true;
            }
        } else if href == "/people/me" {
            s.open_people(tx);
            s.edit_profile(Some(session.user.clone()), false);
        } else if external(href) {
            let _ = tx.open_url(href);
        }
    })
}

#[test]
fn message_markup_preserves_unicode_and_rejects_unsafe_links() {
    let m = Message::parse(
        "Went with **Your first bill**, *for now*, see `proration.ts` and [the page](https://x.co/p)\n\n- one\n- two\n> said so\n@Maya Chen and @Maya, not @nobody or me@maya.co",
        vec!["@Maya", "@Maya Chen"],
    );
    assert_eq!(
        m.body,
        "Went with Your first bill, for now, see proration.ts and the page\n• one\n• two\n│ said so\n@Maya Chen and @Maya, not @nobody or me@maya.co"
    );
    assert_eq!(m.links.len(), 1);
    assert_eq!(m.spans.len(), 7);
    let m = Message::parse(
        "😀 [My page](/people/me) **bold *here* now** `**code**`",
        vec![],
    );
    assert_eq!(m.body, "😀 My page bold here now **code**");
    assert_eq!(m.links.len(), 1);
    for bad in [
        r"/\evil.com",
        "//evil.com",
        "/%5Cevil.com",
        r"/a\b",
        "javascript:alert(1)",
        "/work/..",
        "file:///tmp/x",
        "https://",
    ] {
        let raw = format!("[x]({bad})");
        let msg = Message::parse(&raw, vec![]);
        assert!(msg.links.is_empty());
        assert_eq!(msg.body, raw);
    }
}

#[test]
fn message_markup_matches_the_typed_source_at_edges() {
    let parse = |raw: &str| Message::parse(raw, vec!["@Maya"]);
    let spans = |m: &Message, weight| {
        m.spans
            .iter()
            .filter(|s| s.weight == Some(weight))
            .map(|s| m.body[s.start as usize..s.end as usize].to_owned())
            .collect::<Vec<_>>()
    };
    // A mention starts a typed word: styling marks before it count, rendered text does not.
    assert_eq!(spans(&parse("(**@Maya** said)"), 650.), ["@Maya"]);
    assert!(spans(&parse("`a `@Maya"), 650.).is_empty());
    let m = parse("****a**");
    assert_eq!(
        (m.body.as_str(), spans(&m, 600.)),
        ("**a", vec!["**a".into()])
    );
    // Later spans win, so the quote's ink must come before the link's.
    let m = parse("> see [x](https://x.co)");
    let ink = m.spans.iter().rfind(|s| s.color.is_some()).unwrap();
    assert_eq!(&m.body[ink.start as usize..ink.end as usize], "x");
    // A link is offered exactly when the system can open it.
    for (href, links) in [
        ("https://de.wikipedia.org/wiki/Z\u{fc}rich", 1),
        ("https://x.co:8080/a?b=c#d", 1),
        ("https://x.co/%zz", 0),
        ("https://x.co/{id}", 0),
        ("https://good.co@evil.co/", 0),
    ] {
        let raw = format!("[x]({href})");
        let m = parse(&raw);
        assert_eq!(m.links.len(), links, "{href}");
        assert_eq!(m.body, if links == 1 { "x" } else { &raw });
    }
}
