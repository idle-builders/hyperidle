//! Where the person is, written as the address the old app gives it (App.tsx, app-ref.ts),
//! and the history Back and Forward walk.

use std::fmt;

/// What `?app=` names (app-ref.ts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppRef {
    Document(String),
    Task(String),
    Message { thread: String, id: String },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Conversations,
    NewConversation {
        team: Option<String>,
    },
    /// A review keeps the address of its conversation.
    Conversation {
        id: String,
        review: Option<String>,
        first: bool,
    },
    Work,
    Task {
        id: String,
        part: Option<String>,
    },
    Knowledge,
    Document {
        id: String,
        edit: bool,
    },
    /// `me` is your own page.
    Person {
        id: String,
        open: Option<String>,
    },
    Team {
        name: String,
    },
    Workflow {
        id: String,
    },
    Plugin {
        id: String,
        team: Option<String>,
    },
    Start,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Route {
    pub page: Page,
    pub app: Option<AppRef>,
}

impl From<Page> for Route {
    fn from(page: Page) -> Self {
        Self { page, app: None }
    }
}

impl Route {
    pub fn conversation(id: impl Into<String>) -> Self {
        Page::Conversation {
            id: id.into(),
            review: None,
            first: false,
        }
        .into()
    }

    pub fn review(thread: impl Into<String>, message: impl Into<String>) -> Self {
        Page::Conversation {
            id: thread.into(),
            review: Some(message.into()),
            first: false,
        }
        .into()
    }

    pub fn task(id: impl Into<String>) -> Self {
        Page::Task {
            id: id.into(),
            part: None,
        }
        .into()
    }

    pub fn document(id: impl Into<String>) -> Self {
        Page::Document {
            id: id.into(),
            edit: false,
        }
        .into()
    }

    pub fn person(id: impl Into<String>) -> Self {
        Page::Person {
            id: id.into(),
            open: None,
        }
        .into()
    }

    /// Reads an address the way react-router matches it. One that names no screen is the
    /// conversation list.
    pub fn parse(address: &str) -> Self {
        let address = address.split('#').next().unwrap_or_default();
        let (path, search) = address.split_once('?').unwrap_or((address, ""));
        let search = Search::parse(search);
        let segments = segments(path);
        let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
        let is = |word: &str, name: &str| word.eq_ignore_ascii_case(name);
        let page = match segments[..] {
            [a] if is(a, "start") => return Page::Start.into(),
            [a] if is(a, "conversations") => Some(Page::Conversations),
            [a, b] if is(a, "conversations") && is(b, "new") => Some(Page::NewConversation {
                team: search.filled("team"),
            }),
            [a, id] if is(a, "conversations") => Some(Page::Conversation {
                id: param(id),
                review: search.filled("review"),
                first: search.get("first") == Some("1"),
            }),
            [a] if is(a, "work") => Some(Page::Work),
            [a, id] if is(a, "work") => Some(Page::Task {
                id: param(id),
                part: search.filled("part"),
            }),
            [a] if is(a, "knowledge") => Some(Page::Knowledge),
            [a, id] if is(a, "knowledge") => Some(Page::Document {
                id: param(id),
                edit: search.get("edit").is_some(),
            }),
            [a, id] if is(a, "people") => Some(Page::Person {
                id: param(id),
                open: search.filled("open"),
            }),
            [a, name] if is(a, "teams") => Some(Page::Team { name: param(name) }),
            [a, id] if is(a, "workflows") => Some(Page::Workflow { id: param(id) }),
            [a, id] if is(a, "plugins") => Some(Page::Plugin {
                id: param(id),
                team: search.filled("team"),
            }),
            _ => None,
        };
        match page {
            Some(page) => Self {
                page,
                app: search.filled("app").map(|app| AppRef::parse(&app)),
            },
            None => Page::Conversations.into(),
        }
    }
}

impl AppRef {
    fn parse(param: &str) -> Self {
        if let Some(id) = param.strip_prefix("task:") {
            return Self::Task(id.into());
        }
        if let Some((thread, id)) = param
            .strip_prefix("message:")
            .and_then(|rest| rest.split_once(':'))
            && !thread.is_empty()
            && !id.is_empty()
            && !id.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        {
            return Self::Message {
                thread: thread.into(),
                id: id.into(),
            };
        }
        Self::Document(param.into())
    }

    fn param(&self) -> String {
        match self {
            Self::Document(id) => id.clone(),
            Self::Task(id) => format!("task:{id}"),
            Self::Message { thread, id } => format!("message:{thread}:{id}"),
        }
    }
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut query = Vec::new();
        let mut add = |name: &str, value: &Option<String>| {
            if let Some(value) = value {
                query.push(format!("{name}={}", component(value)));
            }
        };
        let path = match &self.page {
            Page::Conversations => "/conversations".to_owned(),
            Page::NewConversation { team } => {
                add("team", team);
                "/conversations/new".into()
            }
            Page::Conversation { id, review, first } => {
                add("review", review);
                add("first", &first.then(|| "1".into()));
                format!("/conversations/{}", component(id))
            }
            Page::Work => "/work".into(),
            Page::Task { id, part } => {
                add("part", part);
                format!("/work/{}", component(id))
            }
            Page::Knowledge => "/knowledge".into(),
            Page::Document { id, edit } => {
                if *edit {
                    query.push("edit".into());
                }
                format!("/knowledge/{}", component(id))
            }
            Page::Person { id, open } => {
                add("open", open);
                format!("/people/{}", component(id))
            }
            Page::Team { name } => format!("/teams/{}", component(name)),
            Page::Workflow { id } => format!("/workflows/{}", component(id)),
            Page::Plugin { id, team } => {
                add("team", team);
                format!("/plugins/{}", component(id))
            }
            Page::Start => "/start".into(),
        };
        // The old app writes `?app=` through URLSearchParams, the rest by encodeURIComponent.
        if self.page != Page::Start
            && let Some(app) = &self.app
        {
            query.push(format!("app={}", form(&app.param())));
        }
        f.write_str(&path)?;
        if !query.is_empty() {
            write!(f, "?{}", query.join("&"))?;
        }
        Ok(())
    }
}

/// The decoded path, one segment each: empty ones and `.`/`..` resolved as react-router does.
/// One malformed escape leaves the whole path as written.
fn segments(path: &str) -> Vec<String> {
    let mut raw: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                raw.pop();
            }
            segment => raw.push(segment),
        }
    }
    raw.iter()
        .map(|s| decode(s).map(|s| s.replace('/', "%2F")))
        .collect::<Option<Vec<_>>>()
        .unwrap_or_else(|| raw.iter().map(|s| (*s).to_owned()).collect())
}

fn param(segment: &str) -> String {
    segment.replace("%2F", "/")
}

fn hex(byte: Option<&u8>) -> Option<u8> {
    char::from(*byte?).to_digit(16).map(|d| d as u8)
}

/// The bytes behind `%XX`; `None` for the first `%` that is not one, unless `lax`.
fn unescape(text: &str, lax: bool) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let pair = (bytes[at] == b'%').then(|| (hex(bytes.get(at + 1)), hex(bytes.get(at + 2))));
        match pair {
            Some((Some(high), Some(low))) => {
                out.push(high * 16 + low);
                at += 3;
                continue;
            }
            Some(_) if !lax => return None,
            _ => out.push(bytes[at]),
        }
        at += 1;
    }
    Some(out)
}

/// decodeURIComponent.
fn decode(text: &str) -> Option<String> {
    String::from_utf8(unescape(text, false)?).ok()
}

fn encode(text: &str, plain: &[u8], space: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || plain.contains(&byte) {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push_str(space);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// encodeURIComponent.
pub(crate) fn component(text: &str) -> String {
    encode(text, b"-_.!~*'()", "%20")
}

/// URLSearchParams' own writing.
pub(crate) fn form(text: &str) -> String {
    encode(text, b"*-._", "+")
}

/// URLSearchParams' reading.
struct Search(Vec<(String, String)>);

impl Search {
    fn parse(search: &str) -> Self {
        let read = |text: &str| {
            let bytes = unescape(&text.replace('+', " "), true).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        };
        Self(
            search
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| {
                    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
                    (read(name), read(value))
                })
                .collect(),
        )
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find_map(|(n, value)| (n == name).then_some(value.as_str()))
    }

    fn filled(&self, name: &str) -> Option<String> {
        self.get(name).filter(|v| !v.is_empty()).map(str::to_owned)
    }
}

/// The browser's history.
#[derive(Debug)]
pub struct History {
    /// Each address with what the browser would keep in its history state.
    entries: Vec<(Route, Option<Removed>)>,
    at: usize,
}

/// The plugin just removed, which the team's page offers to undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Removed {
    pub id: String,
    pub name: String,
}

impl Default for History {
    fn default() -> Self {
        Self {
            entries: vec![Default::default()],
            at: 0,
        }
    }
}

impl History {
    pub fn current(&self) -> &Route {
        &self.entries[self.at].0
    }

    pub fn removed(&self) -> Option<&Removed> {
        self.entries[self.at].1.as_ref()
    }

    pub fn set_removed(&mut self, removed: Removed) {
        self.entries[self.at].1 = Some(removed);
    }

    /// Where Back would go.
    pub fn previous(&self) -> Option<&Route> {
        Some(&self.entries.get(self.at.checked_sub(1)?)?.0)
    }

    /// Where Forward would go.
    pub fn next(&self) -> Option<&Route> {
        Some(&self.entries.get(self.at + 1)?.0)
    }

    /// `navigate(to)`: a new entry even for where you are, and nothing ahead of it survives.
    pub fn push(&mut self, route: Route) {
        self.entries.truncate(self.at + 1);
        self.entries.push((route, None));
        // BrowserRouter uses Chromium's 50-entry session history.
        if self.entries.len() > 50 {
            self.entries.remove(0);
        }
        self.at = self.entries.len() - 1;
    }

    /// `navigate(to, { replace: true })`.
    pub fn replace(&mut self, route: Route) {
        self.entries[self.at] = (route, None);
    }

    pub fn back(&mut self) -> bool {
        let can = self.at > 0;
        self.at -= usize::from(can);
        can
    }

    pub fn forward(&mut self) -> bool {
        let can = self.at + 1 < self.entries.len();
        self.at += usize::from(can);
        can
    }
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
