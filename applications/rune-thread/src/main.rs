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

mod send;
#[cfg(test)]
mod tests;
use rune::{TextEdit, text_input};
use send::Receipt;
use std::sync::mpsc;

#[derive(Debug, PartialEq)]
#[cfg_attr(test, derive(Clone))]
struct Message {
    sender: String,
    client_key: Option<String>,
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
const OFFLINE: &str = "Server unavailable · Reconnecting…";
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
        let mut client_key = None;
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
                "plain" => {
                    client_key = m
                        .get("clientKey")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    payload.get("text").and_then(Value::as_str).ok_or(INVALID)?
                }
                "review" => "Review · unavailable in reader",
                "questionnaire" => "Questions · unavailable in reader",
                "huddle" => "Huddle · unavailable in reader",
                "answer" | "verdict" => "Response · unavailable in reader",
                _ => "Unsupported message",
            }
        };
        rows.push(Message {
            sender: sender.into(),
            client_key,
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
    let response = client.send(request).map_err(|_| OFFLINE)?;
    if matches!(response.status(), 408 | 429 | 500..=599) {
        return Err(OFFLINE);
    }
    if (300..400).contains(&response.status()) {
        return Err(INVALID);
    }
    if response.status() != 200 {
        return Err(UNAVAILABLE);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| INVALID)?;
    decode(std::str::from_utf8(&bytes).map_err(|_| INVALID)?, id)
}

impl Page {
    fn confirms(&self, sender: &str, key: &str, text: &str) -> bool {
        self.rows
            .iter()
            .any(|m| m.sender == sender && m.client_key.as_deref() == Some(key) && m.body == text)
    }
}

fn current_user(client: &Client, port: u16, key: &str) -> Option<String> {
    let req = Request::get(format!("http://127.0.0.1:{port}/api/health/auth"))
        .header("X-API-Key", key)
        .timeout(Duration::from_secs(5));
    let res = client.send(&req).ok()?;
    if res.status() != 200 {
        return None;
    }
    let bytes = res.read_to_end_limited(4096).ok()?;
    let root = rune_json::parse_owned_with(
        std::str::from_utf8(&bytes).ok()?,
        rune_json::ParseOptions::default().reject_duplicate_keys(true),
    )
    .ok()?;
    root.get("userId")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

type Mailbox = Mutex<Option<Snapshot>>;

// Keep only the latest snapshot while the window sleeps. A denial must be
// displayed before a successful refresh can restore the conversation.
// Return whether to reject sends queued before the UI sees the denial.
fn publish(mailbox: &Mailbox, next: Snapshot) -> bool {
    let mut slot = mailbox.lock().unwrap();
    if next == Err(UNAVAILABLE) || !matches!(*slot, Some(Err(_))) {
        *slot = Some(next);
    }
    matches!(*slot, Some(Err(UNAVAILABLE)))
}

const RECENT: usize = 80;
struct Outgoing {
    key: String,
    text: String,
    reply: mpsc::Sender<Receipt>,
}
enum Delivery {
    Editing,
    Sending(String, mpsc::Receiver<Receipt>),
    Uncertain(String),
    Refused(&'static str),
}
impl State {
    fn new(page: Snapshot) -> Self {
        Self {
            start: page
                .as_ref()
                .map_or(0, |p| p.rows.len().saturating_sub(RECENT)),
            page,
            updates: None,
            draft: TextEdit::default(),
            sender: None,
            delivery: Delivery::Editing,
        }
    }
    fn valid(&self) -> bool {
        !self.draft.text.trim().is_empty()
            && self.draft.text.encode_utf16().count() <= 16384
            && !self.draft.is_composing()
    }
    fn submit(&mut self) {
        if self.page.is_err() || !self.valid() {
            return;
        }
        let Some(sender) = &self.sender else { return };
        let key = match &self.delivery {
            Delivery::Sending(..) => return,
            Delivery::Uncertain(key) => key.clone(),
            _ => format!("rune:{:032x}", u128::from_be_bytes(random_key())),
        };
        let (reply, rx) = mpsc::channel();
        if sender
            .send(Outgoing {
                key: key.clone(),
                text: self.draft.text.clone(),
                reply,
            })
            .is_ok()
        {
            self.delivery = Delivery::Sending(key, rx);
        } else {
            self.delivery = Delivery::Uncertain(key);
        }
    }
    fn reset(&mut self) {
        self.draft = TextEdit::default();
        self.delivery = Delivery::Editing;
    }
}

fn random_key() -> [u8; 16] {
    use std::hash::{BuildHasher, RandomState};
    let mut key = [0; 16];
    for part in key.chunks_exact_mut(8) {
        part.copy_from_slice(&RandomState::new().hash_one(()).to_be_bytes());
    }
    key
}

struct State {
    start: usize,
    draft: TextEdit,
    delivery: Delivery,
    sender: Option<mpsc::Sender<Outgoing>>,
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
    let (tx, rx) = mpsc::channel();
    s.sender = Some(tx);
    thread::spawn(move || {
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        let request = open_request(port, &id, &key);
        let mut page = load(&client, &request, &id);
        while Arc::weak_count(&mailbox) > 0 {
            let denied = publish(&mailbox, page);
            wake();
            match rx.recv_timeout(Duration::from_secs(2)) {
                Ok(cmd) => {
                    let mut result = if denied {
                        Receipt::Denied
                    } else {
                        send::send(&client, port, &id, &key, &cmd.text, &cmd.key)
                    };
                    if result == Receipt::Uncertain {
                        // Retry keys are scoped to a sender. Only confirm against our own visible text.
                        let actor = current_user(&client, port, &key);
                        page = load(&client, &request, &id);
                        if let (Some(actor), Ok(snapshot)) = (actor, &page) {
                            if snapshot.confirms(&actor, &cmd.key, &cmd.text) {
                                result = Receipt::Sent;
                            }
                        }
                        let _ = cmd.reply.send(result);
                        continue;
                    }
                    if result == Receipt::Denied {
                        publish(&mailbox, Err(UNAVAILABLE));
                    }
                    let _ = cmd.reply.send(result);
                    wake();
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            page = load(&client, &request, &id);
        }
    });
}

fn poll(s: &mut State, _: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Delivery::Sending(key, rx) = &s.delivery {
        let result = match rx.try_recv() {
            Ok(r) => Some(r),
            Err(mpsc::TryRecvError::Disconnected) => Some(Receipt::Uncertain),
            _ => None,
        };
        if let Some(result) = result {
            changed = true;
            match result {
                Receipt::Sent => {
                    s.reset();
                    tx.focus("draft", false);
                }
                Receipt::Denied => {
                    s.reset();
                    s.page = Err(UNAVAILABLE);
                    return true;
                }
                Receipt::Refused(reason) => {
                    s.delivery = Delivery::Refused(reason);
                    tx.focus("draft", false);
                }
                Receipt::Uncertain => s.delivery = Delivery::Uncertain(key.clone()),
            }
        }
    }
    let Some(rx) = &s.updates else { return changed };
    let next = match rx.upgrade() {
        Some(mailbox) => match mailbox.lock().unwrap().take() {
            Some(page) => page,
            None => return changed,
        },
        None => Err(UNAVAILABLE),
    };
    if next == s.page {
        return changed;
    }
    if let Ok(page) = &next {
        // Keep the same first message on append, including while reading above the tail.
        s.start = s
            .page
            .as_ref()
            .ok()
            .and_then(|old| {
                let mounted: HashSet<_> = old.rows[s.start..].iter().map(|m| &m.id).collect();
                page.rows.iter().position(|m| mounted.contains(&m.id))
            })
            .unwrap_or_else(|| page.rows.len().saturating_sub(RECENT));
    } else if next == Err(UNAVAILABLE) {
        s.reset();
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
    for m in page.rows.iter().skip(s.start) {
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
        .scroll_anchor()
        .child(list);
    let mut footer = row()
        .w_full()
        .px(30.)
        .py(10.)
        .gap(12.)
        .child(text(format!("{} messages", page.rows.len())).color(muted))
        .child(el().grow(1.));
    if s.start > 0 {
        footer = footer.child(
            text("Show earlier")
                .color(accent)
                .key("earlier")
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    if let Some(first) = s.page.as_ref().ok().and_then(|p| p.rows.get(s.start)) {
                        tx.scroll_center_in_instant("timeline", format!("message-{}", first.id));
                        s.start = s.start.saturating_sub(RECENT);
                    }
                }),
        );
    }
    footer = footer.child(
        text("Jump to latest ↓")
            .color(accent)
            .key("latest")
            .role("button")
            .focusable(true)
            .on_press(|s: &mut State, tx: &mut Tx| {
                if let Ok(page) = &s.page {
                    s.start = page.rows.len().saturating_sub(RECENT);
                }
                tx.scroll_to_bottom("timeline")
            }),
    );
    let (label, id, hint) = match s.delivery {
        Delivery::Sending(..) => ("Sending…", "sending", ""),
        Delivery::Uncertain(_) => (
            "Retry",
            "retry",
            "Delivery unconfirmed. Retry won’t send twice.",
        ),
        Delivery::Refused(reason) => ("Send", "send", reason),
        Delivery::Editing if s.draft.text.encode_utf16().count() > 16384 => {
            ("Send", "send", "Message too long. Shorten it to send.")
        }
        _ => ("Send", "send", "⌘ Return to send"),
    };
    let locked = matches!(s.delivery, Delivery::Sending(..) | Delivery::Uncertain(_));
    let input = if locked {
        col().h(68.).scroll(ScrollSpec::default()).child(
            text(s.draft.text.clone())
                .w_full()
                .wrap()
                .font(TextStyle::new(15., 400.))
                .selectable(true)
                .color(muted),
        )
    } else {
        rune::auto_grow(
            text_input(&s.draft, TextStyle::new(15., 400.))
                .key("draft")
                .label("Message")
                .placeholder("Write a message…", muted)
                .return_inserts_newline(true)
                .indent_with_tab(false)
                .on_edit(|s: &mut State| &mut s.draft)
                .on_submit(|s: &mut State, _| s.submit())
                .on_input_change(|s: &mut State, _: &mut Tx| {
                    if matches!(s.delivery, Delivery::Refused(_)) {
                        s.delivery = Delivery::Editing;
                    }
                })
                .color(ink)
                .w_full(),
            2,
            5,
        )
        .key("draft-scroll")
    };
    let enabled = s.valid() && id != "sending";
    let button = el()
        .key(id)
        .label(label)
        .role("button")
        .focusable(enabled)
        .disabled(!enabled)
        .radius(8.)
        .px(19.)
        .py(10.)
        .fill(if enabled {
            accent
        } else {
            Color::srgb(0xe9e8e4)
        })
        .child(
            text(label)
                .color(if enabled { paper } else { muted })
                .font(TextStyle::new(14., 600.)),
        )
        .on_press(|s: &mut State| s.submit());
    let mut actions = row()
        .w_full()
        .gap(16.)
        .child(text(hint).color(muted).font(TextStyle::new(13., 400.)))
        .child(el().grow(1.));
    if id == "retry" {
        actions = actions.child(
            text("Discard draft")
                .color(ink)
                .key("discard")
                .role("button")
                .focusable(true)
                .on_press(|s: &mut State| s.reset()),
        );
    }
    let composer = col()
        .w_full()
        .px(30.)
        .py(14.)
        .gap(10.)
        .child(
            col()
                .child(input)
                .w_full()
                .padding(12.)
                .radius(9.)
                .fill(Color::srgb(0xffffff)),
        )
        .child(actions.child(button));
    base.child(header)
        .child(el().h(1.).w_full().fill(Color::srgb(0xe4e1d9)))
        .child(timeline)
        .child(footer)
        .child(composer)
}
fn main() {
    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        ..AppSpec::new(
            "HyperIdle · Conversation",
            (740., 760.),
            || State::new(Err("Opening conversation…")),
            view,
        )
    });
}
