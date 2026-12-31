//! The bell's list (Sidebar.tsx `Notifications`): what happened in things you follow.

use super::{Sidebar, nav};
use crate::{
    State,
    design::surfaces,
    load::Load,
    local::Connection,
    reader::{object, string},
    route::{Page, Route},
    sidebar_lists::{Clock, Names, Notification, age, note_what},
};
use rune::{El, Tx, Waker};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

const EMPTY: &str = "Nothing yet. What happens in what you follow shows up here.";

/// One notification as the list draws it, apart from its title.
pub(super) struct Row {
    id: String,
    object_id: String,
    /// The page of what it is about.
    route: Option<Route>,
    unread: bool,
    /// What stands in for a title that has not been read: the name of a person.
    name: String,
    age: String,
    what: String,
}

pub(super) fn rows(inbox: &[Notification], names: &Names, you: &str, clock: Clock) -> Vec<Row> {
    let mut newest: Vec<_> = inbox.iter().collect();
    newest.sort_by(|a, b| b.change.at.cmp(a.change.at));
    newest
        .into_iter()
        .map(|n| {
            let id = n.change.object_id;
            Row {
                id: n.id.into(),
                object_id: id.into(),
                route: match n.change.object {
                    "thread" => Some(Route::conversation(id)),
                    "task" => Some(Route::task(id)),
                    "document" => Some(Route::document(id)),
                    "user" => Some(Route::person(id)),
                    _ => None,
                },
                unread: !n.read,
                name: names.get(id).cloned().unwrap_or_default(),
                age: age(n.change.at, clock),
                what: note_what(&n.change, names, you),
            }
        })
        .collect()
}

/// What is titled by a read: the action, the kind of thing it answers for and its title's name.
const TITLED: [(&str, &str, &str); 3] = [
    ("search_tasks", "task", "title"),
    ("search_documents", "document", "title"),
    ("search_threads", "thread", "computedTitle"),
];

/// The open list's titles. They are read again each time it opens.
#[derive(Default)]
pub(super) struct Notes {
    /// The ids asked about, in the order of [`TITLED`].
    asked: [BTreeSet<String>; 3],
    /// The reads under way, each with its title's name. The titles change once all have answered.
    reads: Vec<(Load, &'static str)>,
    titles: HashMap<String, String>,
}

impl Notes {
    /// Reads the titles again if the list is about other things than those asked about.
    pub(super) fn ask(&mut self, inbox: &[Notification], link: &Connection, wake: &Waker) {
        let asked = TITLED.map(|(_, object, _)| {
            inbox
                .iter()
                .filter(|n| n.change.object == object)
                .map(|n| n.change.object_id.to_owned())
                .collect::<BTreeSet<_>>()
        });
        if asked == self.asked {
            return;
        }
        self.reads = TITLED
            .iter()
            .zip(&asked)
            .filter(|(_, ids)| !ids.is_empty())
            .map(|(&(action, _, title), ids)| {
                let ids = ids.iter().map(|id| Value::from(id.as_str())).collect();
                let body = object([("ids", Value::Array(ids))]);
                let load = Load::new(link, action, body.to_string(), &[], wake.clone());
                (load, title)
            })
            .collect();
        if self.reads.is_empty() {
            self.titles.clear();
        }
        self.asked = asked;
    }

    /// Takes the titles once every read has answered. A refused one gives none.
    pub(super) fn poll(&mut self) -> bool {
        let mut waiting = false;
        let mut arrived = false;
        for (load, _) in &mut self.reads {
            arrived |= load.poll();
            waiting |= load.data().is_none() && load.problem().is_none();
        }
        if waiting || !arrived {
            return false;
        }
        self.titles = self
            .reads
            .drain(..)
            .flat_map(|(load, title)| {
                let rows = load.data().and_then(Value::as_array);
                rows.into_iter()
                    .flatten()
                    .filter_map(|row| Some((string(row, "id")?.into(), string(row, title)?.into())))
                    .collect::<Vec<(String, String)>>()
            })
            .collect();
        true
    }

    #[cfg(test)]
    pub(super) fn loading(&self) -> bool {
        self.reads.iter().any(|(load, _)| load.pending())
    }
}

pub(super) fn view(sidebar: &Sidebar, notes: &Notes) -> El {
    let mark_all = nav::notes_act("notes-mark-all", "Mark all read").on_press(State::mark_all_read);
    let close = nav::notes_x("notes-close").on_press(|s: &mut State, tx: &mut Tx| {
        s.close_bell();
        tx.blur();
    });
    let rows = sidebar.cache.notes.iter().map(|row| {
        let title = notes.titles.get(&row.object_id).unwrap_or(&row.name);
        let key = format!("note-{}", row.id);
        let (id, route, unread) = (row.id.clone(), row.route.clone(), row.unread);
        nav::note(key, title, &row.age, &row.what, unread).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.open_note(unread.then(|| id.clone()), route.clone(), tx);
            },
        )
    });
    let settings = nav::notes_act("notes-settings", "Change what you are told about").on_press(
        |s: &mut State, tx: &mut Tx| {
            s.close_bell();
            let start = Page::Person {
                id: "me".into(),
                open: Some("start".into()),
            };
            s.go_new(start.into(), tx);
        },
    );
    surfaces::notes(
        std::iter::once(nav::notes_head(mark_all, close))
            .chain(
                sidebar
                    .cache
                    .notes
                    .is_empty()
                    .then(|| nav::nav_empty(EMPTY)),
            )
            .chain(rows)
            .chain([nav::notes_foot(settings)]),
    )
}

impl State {
    pub(super) fn toggle_bell(&mut self) {
        let clock = self.clock();
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.notes = match sidebar.notes {
                Some(_) => None,
                None => Some(Notes::default()),
            };
            sidebar.sync(clock);
        }
        self.sync_notes();
    }

    fn close_bell(&mut self) {
        if let Some(sidebar) = &mut self.sidebar {
            sidebar.notes = None;
        }
    }

    /// Asks for the titles the open list still needs.
    pub(super) fn sync_notes(&mut self) {
        let wake = self.wake.clone();
        if let (Ok(session), Some(sidebar)) = (&self.status, &mut self.sidebar)
            && let Some(notes) = &mut sidebar.notes
        {
            let wake = wake.unwrap_or_else(|| std::sync::Arc::new(|| {}));
            notes.ask(&sidebar.data.inbox(), &session.link, &wake);
        }
    }

    fn mark_all_read(&mut self) {
        let Some(sidebar) = &self.sidebar else {
            return;
        };
        let unread = sidebar.cache.notes.iter().filter(|row| row.unread);
        let ids = unread.map(|row| row.id.clone()).collect();
        self.read_from_bell(ids);
    }

    /// The old list reads your notifications again even when it had nothing to mark.
    fn read_from_bell(&mut self, ids: Vec<String>) {
        if !ids.is_empty() {
            self.mark_read(ids);
        } else if let Some(sidebar) = &self.sidebar {
            let topic = format!("user:{}", sidebar.data.you());
            self.reread(&topic);
        }
    }

    fn open_note(&mut self, unread: Option<String>, route: Option<Route>, tx: &mut Tx) {
        self.read_from_bell(unread.into_iter().collect());
        self.close_bell();
        if let Some(route) = route {
            self.go(route, tx);
        }
    }
}
