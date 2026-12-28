//! Find or ask (Find.tsx, find-hits.ts): the box over the page that lists what matched as one
//! types, with a preview beside it, and the switch to Ask.

use crate::design::controls::{self, seg_button};
use crate::design::{palette, surfaces, theme};
use crate::{
    State,
    local::{Connection, json},
    navigation::{self, Pending},
    reader::Failure,
    route::{AppRef, Route},
};
use rune::{El, Key, KeyEvent, ScrollSpec, TextEdit, Tx, col, el};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{collections::HashSet, ops::Range};

/// How long typing rests before the server is asked.
const WAIT: f64 = 0.15;

/// The groups as they are listed: the server's name, the heading, and the preview's word.
const GROUPS: [(&str, &str, &str); 4] = [
    ("documents", "Knowledge", "Document"),
    ("apps", "Apps", "App"),
    ("conversations", "Conversations", "Thread"),
    ("work", "Work", "Task"),
];

#[derive(Debug, PartialEq)]
pub struct Hit {
    key: String,
    group: usize,
    title: String,
    snippet: String,
    team: Option<String>,
    at: String,
    to: Route,
}

/// Where an app opens: beside the conversation or task it was made in, else as its own page.
fn app_route(value: &Value, id: &str) -> Option<Route> {
    let on = value.get("on").filter(|on| !matches!(on, Value::Null));
    let Some(on) = on else {
        return Some(Route::document(id));
    };
    let at = on.get("id")?.as_str()?;
    let beside = match on.get("kind")?.as_str()? {
        "thread" => Route::conversation(at),
        "task" => Route::task(at),
        _ => return None,
    };
    let app = match value.get("kind")?.as_str()? {
        "message" => AppRef::Message {
            thread: at.to_owned(),
            id: id.to_owned(),
        },
        _ => AppRef::Document(id.to_owned()),
    };
    Some(Route {
        app: Some(app),
        ..beside
    })
}

/// HTML collapses spaces and line breaks in a hit.
fn words(text: &str) -> String {
    text.split([' ', '\n', '\r', '\t'])
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse(data: &Value) -> Option<Vec<Hit>> {
    let mut hits = Vec::new();
    let mut addresses = HashSet::new();
    for (group, (source, _, _)) in GROUPS.into_iter().enumerate() {
        for value in data.get(source)?.as_array()? {
            let string = |key| Some(value.get(key)?.as_str()?.to_owned());
            let id = string("id")?;
            let to = match source {
                "documents" => Route::document(id),
                "apps" => app_route(value, &id)?,
                "conversations" => Route::conversation(id),
                _ => Route::task(id),
            };
            let mut key = format!("find-hit-{to}");
            if !addresses.insert(key.clone()) {
                key.push_str(&format!("#{}", hits.len()));
            }
            hits.push(Hit {
                key,
                to,
                group,
                title: words(value.get("title")?.as_str()?),
                snippet: words(value.get("snippet")?.as_str()?),
                team: string("team"),
                at: string("at")?,
            });
        }
    }
    Some(hits)
}

pub fn load(client: &Client, link: &Connection, query: &str) -> Result<Vec<Hit>, Failure> {
    let url = format!(
        "{}/api/search?q={}",
        link.endpoint,
        crate::route::component(query)
    );
    let response = client
        .send(&Request::get(url).header("X-API-Key", &link.key))
        .map_err(|_| Failure::Other)?;
    if response.status() != 200 {
        return Err(Failure::Other);
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Failure::Other)?;
    std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .as_ref()
        .and_then(parse)
        .ok_or(Failure::Other)
}

/// The bytes of `text` the first match of `query` covers, ignoring case; empty without one.
/// Counted in UTF-16 units, as the old app cut it.
pub(crate) fn found_at(text: &str, query: &str) -> Range<usize> {
    let lower = text.to_lowercase();
    let Some(at) = lower
        .find(&query.to_lowercase())
        .filter(|_| !query.is_empty())
    else {
        return 0..0;
    };
    let start = lower[..at].encode_utf16().count();
    let end = start + query.encode_utf16().count();
    let byte = |units: usize| {
        let mut seen = 0;
        text.char_indices()
            .find(|(_, c)| {
                let here = seen >= units;
                seen += c.len_utf16();
                here
            })
            .map_or(text.len(), |(at, _)| at)
    };
    byte(start)..byte(end)
}

#[derive(Default)]
pub struct Find {
    pub active: bool,
    pressed_inside: Option<bool>,
    pub(crate) ask: Option<(crate::draft::Scope, String)>,
    edit: TextEdit,
    /// The row picked; past the list's end it means the last, before its start none.
    sel: isize,
    /// The words the wait or the request is for.
    asked: String,
    due: Option<f64>,
    pending: Option<Pending<Option<Vec<Hit>>>>,
    /// The last answer, kept while newer words wait and when they are refused.
    found: Option<Vec<Hit>>,
}

impl Find {
    pub(crate) fn preediting(&self) -> bool {
        self.edit.preedit().is_some()
    }

    pub(crate) fn ask_initial_text(&self) -> String {
        if self.preediting() {
            String::new()
        } else {
            self.edit.text.clone()
        }
    }

    #[cfg(test)]
    pub(crate) fn set_test_query(&mut self, query: &str) {
        self.edit = TextEdit::new(query);
    }

    /// Asking takes over: nothing is waited for.
    pub(crate) fn pause(&mut self) {
        self.edit.focused = false;
        self.asked.clear();
        self.due = None;
        self.pending = None;
    }

    #[cfg(test)]
    pub(crate) fn searching(&self) -> bool {
        self.due.is_some() || self.pending.is_some()
    }

    /// Asks a moment from now, unless these words are already asked.
    fn search(&mut self, tx: &mut Tx) {
        let display;
        let query = if self.preediting() {
            display = self.edit.display().0;
            display.trim()
        } else {
            self.edit.text.trim()
        };
        if query == self.asked {
            return;
        }
        if self.preediting() {
            self.sel = 0;
        }
        self.asked = query.to_owned();
        self.pending = None;
        self.due = (!query.is_empty()).then(|| tx.clock() + WAIT);
        if let Some(due) = self.due {
            tx.wake_at(due);
        }
    }

    /// What is listed: the last answer, none while the box is empty.
    fn hits(&self) -> &[Hit] {
        match &self.found {
            Some(hits) if !self.asked.is_empty() => hits,
            _ => &[],
        }
    }

    fn picked(&self) -> Option<usize> {
        let last = self.hits().len().checked_sub(1)?;
        usize::try_from(self.sel).ok().map(|sel| sel.min(last))
    }

    /// Takes the words that come back to Find from Ask.
    pub(crate) fn resume(&mut self, question: &str, tx: &mut Tx) {
        if question != self.edit.text {
            self.edit = TextEdit::new(question);
        }
        self.search(tx);
        tx.focus("find-query", false);
    }
}

impl State {
    pub(crate) fn poll_find(&mut self, tx: &mut Tx) -> bool {
        if !self.find.active {
            return false;
        }
        if !tx.pressing()
            && let Some(inside) = self.find.pressed_inside.take()
            && inside != tx.is_hovered("palette")
        {
            self.close_find(tx);
            return true;
        }
        if self.conversation.open {
            return false;
        }
        // The input method can change the displayed words before it commits them.
        self.find.search(tx);
        if let Some(due) = self.find.due {
            if tx.clock() < due {
                tx.wake_at(due);
                return false;
            }
            self.find.due = None;
            let Ok(session) = &self.status else {
                return false;
            };
            let link = session.link.clone();
            let query = self.find.asked.clone();
            // A slow search must not hold up newer words or the workspace worker.
            self.find.pending = Some(navigation::apart(self.wake.clone(), move || {
                load(&crate::transport::client(), &link, &query).ok()
            }));
        }
        let Some(Ok(Some(hits))) = Pending::poll(&mut self.find.pending, crate::load::NO_REASON)
        else {
            return false;
        };
        self.find.found = Some(hits);
        true
    }

    pub fn show_find(&mut self, tx: &mut Tx) {
        if self.find.active || self.conversation.creating {
            return;
        }
        self.find.active = true;
        tx.clear_text_selection();
        tx.focus("find-query", false);
    }

    pub fn close_find(&mut self, tx: &mut Tx) {
        if self.conversation.creating {
            return;
        }
        if self.conversation.open {
            self.conversation = Default::default();
            self.reader.refresh_now();
        }
        self.find = Find::default();
        tx.clear_text_selection();
        tx.blur();
    }

    /// Escape in the box, which the dialog behind it hears too.
    fn escape_find(&mut self, tx: &mut Tx) {
        self.close_find(tx);
        self.close_dialog(tx);
    }

    fn open_find_hit(&mut self, to: Route, tx: &mut Tx) {
        self.close_find(tx);
        self.go(to, tx);
    }

    /// The agent asked unless another is picked: your oldest, then anyone's, then a program.
    fn asker(&self) -> Option<String> {
        let data = &self.sidebar.as_ref()?.data;
        fn field<'a>(user: &'a Value, key: &str) -> &'a str {
            user.get(key).and_then(Value::as_str).unwrap_or("")
        }
        let run = |user: &Value| user.get("run").and_then(Value::as_bool) == Some(true);
        let users: Vec<&Value> = data
            .users()
            .filter(|u| !run(u) && field(u, "role") != "system")
            .collect();
        let oldest = users
            .iter()
            .filter(|u| field(u, "kind") == "ai" && field(u, "status") != "retired")
            .min_by_key(|u| (field(u, "ownerUserId") != data.you(), field(u, "createdAt")));
        if let Some(agent) = oldest {
            return Some(field(agent, "name").to_owned());
        }
        if data.people().is_none() {
            return None;
        }
        ["claude", "codex"]
            .into_iter()
            .find(|program| {
                !users
                    .iter()
                    .any(|u| field(u, "name").eq_ignore_ascii_case(program))
            })
            .map(|program| format!("@{program}"))
    }
}

/// The box's own keys; the field keeps the rest.
fn field_keys(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.find.preediting() {
        return false;
    }
    let last = s.find.hits().len() as isize - 1;
    match event.key {
        Key::Tab => s.open_ask(tx),
        Key::Escape => s.escape_find(tx),
        Key::Down => s.find.sel = (s.find.sel + 1).min(last),
        Key::Up => s.find.sel = (s.find.sel - 1).max(0),
        Key::Enter => {
            if let Some(at) = s.find.picked() {
                let to = s.find.hits()[at].to.clone();
                s.open_find_hit(to, tx);
            }
        }
        _ => return false,
    }
    true
}

pub fn view(state: &State) -> El {
    let find = &state.find;
    let asking = state.conversation.open;
    let modes = controls::seg("Mode")
        .child(seg_button("find-mode-find", "Find", !asking).on_press(State::cancel_conversation))
        .child(seg_button("find-mode-ask", "Ask", asking).on_press(State::open_ask));
    let parts = if asking {
        let t = theme();
        // Today's Ask form fills what it is given: room for it until Ask is the old one.
        let panel = col().h(460.).gap(t.sp_3).padding(t.sp_5);
        let panel = crate::conversation::view(state, panel);
        [
            palette::top(modes, el().grow(1.)),
            col()
                .key("find-ask")
                .shrink()
                .min_h(0.)
                .scroll(ScrollSpec::default())
                .child(panel),
            palette::foot(&[("Tab", "back to find")]),
        ]
    } else {
        let field = palette::field(
            &find.edit,
            "find-query",
            "Find",
            "Find threads, tasks, documents, apps…",
        )
        .on_edit(|s: &mut State| &mut s.find.edit)
        .on_input_change(|s: &mut State, tx: &mut Tx| {
            s.find.sel = 0;
            s.find.search(tx);
        })
        .on_key_preview(field_keys);
        [
            palette::top(modes, field),
            body(state),
            palette::foot(&[("↑↓", "move"), ("↵", "open"), ("Tab", "ask instead")]),
        ]
    };
    // A click that starts and ends on different sides of the box targets the veil.
    let palette =
        surfaces::palette(parts, State::close_find).on_any_press(|s: &mut State, button, _, tx| {
            if button == rune::PointerButton::Primary && tx.is_hovered("palette-back") {
                s.find.pressed_inside = Some(tx.is_hovered("palette"));
            }
        });
    if !asking {
        return palette;
    }
    // Asking, Tab and Escape are the box's wherever in it the keyboard is.
    palette.on_key_preview(|s: &mut State, event, tx| match event.key {
        _ if s.conversation.preediting() => false,
        Key::Tab => {
            s.cancel_conversation(tx);
            true
        }
        Key::Escape => {
            s.escape_find(tx);
            true
        }
        _ => false,
    })
}

fn body(state: &State) -> El {
    let find = &state.find;
    let query = find.asked.as_str();
    let hits = find.hits();
    let picked = find.picked();
    let clock = state.clock();
    let place = |hit: &Hit| {
        let (_, group, _) = GROUPS[hit.group];
        let home = hit
            .team
            .clone()
            .unwrap_or_else(|| crate::sidebar_lists::age(&hit.at, clock));
        format!("{group} · {home}")
    };
    let mut list = Vec::new();
    if !query.is_empty()
        && let Some(agent) = state.asker()
    {
        list.push(palette::ask_row("ask-from-find", &agent, query).on_press(State::open_ask));
    }
    for (at, hit) in hits.iter().enumerate() {
        if at == 0 || hits[at - 1].group != hit.group {
            list.push(palette::group(GROUPS[hit.group].1));
        }
        let to = hit.to.clone();
        let selected = picked.is_some_and(|i| hits[i].to == hit.to);
        list.push(
            palette::hit(hit.key.clone(), &hit.title, &place(hit), selected)
                .on_hover_change(move |s: &mut State, inside, _| {
                    if inside {
                        s.find.sel = at as isize;
                    }
                })
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_find_hit(to.clone(), tx)),
        );
    }
    if query.is_empty() {
        list.push(palette::none(
            "Type to find threads, tasks, documents and apps.",
        ));
    } else if find.found.is_some() && hits.is_empty() {
        list.push(palette::none(&format!(
            "Nothing found for “{query}”. Tab asks an agent instead."
        )));
    }
    let preview = picked.map(|at| {
        let hit = &hits[at];
        (hit, place(hit))
    });
    let preview = palette::preview(preview.as_ref().map(|(hit, place)| palette::Preview {
        kind: GROUPS[hit.group].2,
        title: &hit.title,
        place,
        snippet: &hit.snippet,
        mark: found_at(&hit.snippet, query),
    }));
    palette::body(list, preview)
}
