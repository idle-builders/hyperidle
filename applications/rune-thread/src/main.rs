#![forbid(unsafe_code)]
use rune::{AppSpec, Color, Cx, El, ScrollSpec, TextStyle, Tx, col, el, row, text};
use rune_http::{Client, ClientConfig, ProxyConfig, Request};
use rune_json::Value;
use std::{
    collections::{HashMap, HashSet},
    env,
    sync::{Arc, Mutex, Weak},
    thread,
    time::Duration,
};

#[cfg(test)]
mod tests;

#[derive(Debug, PartialEq)]
#[cfg_attr(test, derive(Clone))]
struct Message {
    id: String,
    author: String,
    agent: bool,
    body: String,
}

#[derive(Debug, PartialEq)]
#[cfg_attr(test, derive(Clone))]
struct Page {
    title: String,
    rows: Vec<Message>,
}

type Snapshot = Result<Page, &'static str>;
const INVALID: &str = "Unexpected server response";
const UNAVAILABLE: &str = "Conversation unavailable";

fn decode(input: &str, expected: &str) -> Snapshot {
    let options = rune_json::ParseOptions::default().reject_duplicate_keys(true);
    let root = rune_json::parse_owned_with(input, options).map_err(|_| INVALID)?;
    if root.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(UNAVAILABLE);
    }
    let data = root.get("data").ok_or(INVALID)?;
    let thread = data.get("thread").ok_or(INVALID)?;
    if thread.get("id").and_then(Value::as_str) != Some(expected)
        || thread.get("deletedAt") != Some(&Value::Null)
    {
        return Err(UNAVAILABLE);
    }
    let title = thread
        .get("computedTitle")
        .and_then(Value::as_str)
        .or_else(|| thread.get("title").and_then(Value::as_str))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Conversation");
    let mut people = HashMap::new();
    for member in data
        .get("members")
        .and_then(Value::as_array)
        .ok_or(INVALID)?
    {
        let id = member.get("id").and_then(Value::as_str).ok_or(INVALID)?;
        let name = member.get("name").and_then(Value::as_str).ok_or(INVALID)?;
        people.insert(
            id,
            (
                name,
                member.get("isAgent").and_then(Value::as_bool) == Some(true),
            ),
        );
    }
    people.insert("system:propagation", ("HyperIdle", false));
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    for m in data
        .get("messages")
        .and_then(Value::as_array)
        .ok_or(INVALID)?
        .iter()
        .rev()
    {
        if m.get("threadId").and_then(Value::as_str) != Some(expected) {
            return Err(INVALID);
        }
        if !m.get("deletedAt").ok_or(INVALID)?.is_null() {
            continue;
        }
        let id = m.get("id").and_then(Value::as_str).ok_or(INVALID)?;
        if !seen.insert(id) {
            return Err(INVALID);
        }
        let sender = m.get("senderId").and_then(Value::as_str).ok_or(INVALID)?;
        let (name, agent) = people.get(sender).copied().unwrap_or(("Someone", false));
        let payload = m.get("payload").ok_or(INVALID)?;
        payload.as_object().ok_or(INVALID)?;
        let kind = m.get("type").and_then(Value::as_str).ok_or(INVALID)?;
        let body = if !m.get("redactedAt").ok_or(INVALID)?.is_null()
            || payload.get("redacted").and_then(Value::as_bool) == Some(true)
        {
            "This message was removed."
        } else {
            match kind {
                "plain" if payload.get("format").and_then(Value::as_str) == Some("html") => {
                    "Embedded app · unavailable in reader"
                }
                "plain"
                    if payload
                        .get("format")
                        .is_some_and(|f| f.as_str() != Some("markdown")) =>
                {
                    return Err(INVALID);
                }
                "plain" => payload.get("text").and_then(Value::as_str).ok_or(INVALID)?,
                "review" => "Review · unavailable in reader",
                "questionnaire" => "Questions · unavailable in reader",
                "huddle" => "Huddle · unavailable in reader",
                "answer" | "verdict" => "Response · unavailable in reader",
                _ => "Unsupported message",
            }
        };
        rows.push(Message {
            id: id.into(),
            author: name.into(),
            agent,
            body: body.into(),
        });
    }
    Ok(Page {
        title: title.into(),
        rows,
    })
}

fn load(client: &Client, request: &Request, id: &str) -> Snapshot {
    let response = client
        .send(request)
        .map_err(|_| "Local server unavailable")?;
    if response.status() != 200 {
        return Err(UNAVAILABLE);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| INVALID)?;
    decode(std::str::from_utf8(&bytes).map_err(|_| INVALID)?, id)
}

type Mailbox = Mutex<Option<Snapshot>>;

// Keep only the latest snapshot while the window sleeps. A denial must be
// displayed before a successful refresh can restore the conversation.
fn publish(mailbox: &Mailbox, next: Snapshot) {
    let mut slot = mailbox.lock().unwrap();
    if !matches!(*slot, Some(Err(_))) {
        *slot = Some(next);
    }
}

struct State {
    page: Snapshot,
    updates: Option<Weak<Mailbox>>,
}

fn open_request(port: u16, id: &str, key: &str) -> Request {
    let body = Value::Object(vec![("id".into(), Value::from(id))]);
    Request::post(format!("http://127.0.0.1:{port}/api/actions/open_thread"))
        .header("X-API-Key", key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.to_string().into_bytes())
}

fn setup(s: &mut State, wake: rune::Waker) {
    let port = env::var("HYPERIDLE_PORT")
        .ok()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|p| *p != 0);
    let (Some(port), Some(id), Some(key)) = (
        port,
        env::var("HYPERIDLE_THREAD_ID")
            .ok()
            .filter(|v| !v.trim().is_empty()),
        env::var("HYPERIDLE_API_KEY")
            .ok()
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_graphic())),
    ) else {
        s.page = Err("Set the local port, thread ID and API key before opening the reader.");
        return;
    };
    let mailbox = Arc::new(Mutex::new(None));
    s.updates = Some(Arc::downgrade(&mailbox));
    thread::spawn(move || {
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        let request = open_request(port, &id, &key);
        while Arc::weak_count(&mailbox) > 0 {
            publish(&mailbox, load(&client, &request, &id));
            wake();
            thread::sleep(Duration::from_secs(2));
        }
    });
}

fn poll(s: &mut State, _: f64, _: &mut Tx) -> bool {
    let Some(rx) = &s.updates else {
        return false;
    };
    let next = match rx.upgrade() {
        Some(mailbox) => match mailbox.lock().unwrap().take() {
            Some(page) => page,
            None => return false,
        },
        None => Err(UNAVAILABLE),
    };
    if s.page == next {
        return false;
    }
    s.page = next;
    true
}

fn view(s: &State, _: &mut Cx<State>) -> El {
    let ink = Color::srgb(0x252521);
    let muted = Color::srgb(0x706e67);
    let accent = Color::srgb(0x21665c);
    let paper = Color::srgb(0xfaf9f5);
    let base = col().w_full().h_full().fill(paper);
    let page = match &s.page {
        Ok(p) => p,
        Err(reason) => {
            return base
                .center()
                .child(text(*reason).font(TextStyle::new(15., 500.)).color(muted));
        }
    };
    let header = col()
        .w_full()
        .px(30.)
        .py(22.)
        .gap(7.)
        .child(
            text("HyperIdle   /   Conversations")
                .color(accent)
                .font(TextStyle::new(13., 600.)),
        )
        .child(
            text(page.title.clone())
                .wrap()
                .w_full()
                .font(TextStyle::new(24., 650.))
                .color(ink),
        );
    let mut list = col()
        .key("history")
        .w_full()
        .px(30.)
        .py(24.)
        .gap(24.)
        .selection_group(true)
        .caret_browsing(true)
        .label("Conversation history");
    for m in &page.rows {
        let color = if m.agent {
            accent
        } else {
            Color::srgb(0x874e38)
        };
        let initial = m
            .author
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string();
        let avatar = el()
            .size(32., 32.)
            .radius(if m.agent { 8. } else { 16. })
            .center()
            .fill(color)
            .child(text(initial).font(TextStyle::new(15., 650.)).color(paper));
        let mut byline = row().gap(9.).child(
            text(m.author.clone())
                .color(ink)
                .font(TextStyle::new(14., 650.)),
        );
        if m.agent {
            byline = byline.child(text("Agent").color(accent).font(TextStyle::new(12., 500.)));
        }
        let body = text(m.body.clone())
            .key(format!("body-{}", m.id))
            .w_full()
            .wrap()
            .selectable(true)
            .selection_color(Color::srgb(0x9adccc))
            .font(TextStyle::new(15., 400.))
            .color(ink);
        list = list.child(
            row()
                .key(format!("message-{}", m.id))
                .w_full()
                .gap(13.)
                .child(avatar)
                .child(col().grow(1.).shrink().gap(6.).child(byline).child(body)),
        );
    }
    let timeline = col()
        .key("timeline")
        .grow(1.)
        .shrink()
        .w_full()
        .scroll(ScrollSpec::stick_bottom())
        .child(list);
    let footer = row()
        .w_full()
        .px(30.)
        .py(14.)
        .child(text(format!("{} messages   ·   Read only", page.rows.len())).color(muted))
        .child(el().grow(1.))
        .child(
            text("Jump to latest ↓")
                .color(accent)
                .key("latest")
                .role("button")
                .focusable(true)
                .on_press(|_: &mut State, tx: &mut Tx| tx.scroll_to_bottom("timeline")),
        );
    base.child(header)
        .child(el().h(1.).w_full().fill(Color::srgb(0xe4e1d9)))
        .child(timeline)
        .child(footer)
}

fn main() {
    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new(
            "HyperIdle · Reader",
            (740., 760.),
            || State {
                page: Err("Opening conversation…"),
                updates: None,
            },
            view,
        )
    });
}
