//! Thread.tsx `NewConversation`: empty until you say what it is about and who is in it. Its box
//! is the composer; Return makes the conversation and sends the first message in one job.

use crate::transport::{Client, Request as HttpRequest};
use crate::{
    State,
    composer::{self, Place, mention},
    design::{compose, content::js_space, marks, page, theme},
    draft::{Record, new_key},
    local::{Connection, json},
    navigation::{self, Pending, UNSENT},
    reader::{object, string},
    route::{Page, Route},
    send::{Receipt, deliver},
    sidebar_lists::Team,
    transport::WriteKey,
};
use rune::{El, ScrollSpec, Tx, col, text};
use serde_json::Value;
use std::{path::PathBuf, time::Duration};

const PLACE: Place = Place {
    label: "Message",
    placeholder: "",
    picker_head: "Bring in",
    picker_keys: ("bring in", "close"),
    start_picking: true,
};

const NOT_STARTED: &str = "It did not start.";
const NOT_SENT: &str = "It did not send.";
const UNCONFIRMED: &str = "Could not confirm creation. Try again. It won’t be created twice.";
const SAVE_FAILED: &str = "Could not save this message locally.";
const TITLE_MAX: usize = 64;

/// thread-timeline.ts `titleFrom`: the first sentence of the first line, without the @names.
pub fn title_from(text: &str, names: &[&str]) -> String {
    let mut line = text.split('\n').next().unwrap_or_default().to_owned();
    for name in names {
        line = line.replace(&format!("@{name}"), "");
    }
    let words: Vec<&str> = line.split(js_space).filter(|w| !w.is_empty()).collect();
    let said = words.join(" ");
    let ends = |&(at, c): &(usize, char)| {
        matches!(c, '.' | '?' | '!') && matches!(said[at + 1..].chars().next(), None | Some(' '))
    };
    let sentence = said
        .char_indices()
        .skip(1)
        .find(ends)
        .map_or(said.as_str(), |(at, _)| &said[..=at]);
    let title = if sentence.encode_utf16().count() <= TITLE_MAX {
        sentence.to_owned()
    } else {
        // As many UTF-16 units as the old app keeps, then back to the last whole word.
        let mut units = 0;
        let cut = sentence
            .char_indices()
            .find(|(_, c)| {
                units += c.len_utf16();
                units > TITLE_MAX
            })
            .map_or(sentence, |(at, _)| &sentence[..at]);
        format!("{}…", cut.rfind(' ').map_or(cut, |at| &cut[..at]))
    };
    if title.is_empty() {
        format!("With {}", names.join(", "))
    } else {
        title
    }
}

/// A create whose answer never came. Asking again under its key cannot make a second one.
#[derive(Clone)]
pub struct Attempt {
    body: String,
    key: WriteKey,
}

pub enum Started {
    /// The conversation exists. Its first message is sent, or saved there to be checked.
    Open(String),
    /// Nothing is left behind.
    Refused(String),
    Unconfirmed(Attempt, String),
}

pub(crate) enum Adjusted {
    Done(String),
    Refused(String),
    /// The write may still have committed; carries the server's words when it gave any.
    Unknown(Option<String>),
}

/// api.ts `call`: the first problem's words when `"ok"` is present, else `error`, else status text.
fn call_words(data: Option<&Value>, reason: &str, fallback: &str) -> String {
    let words = match data.and_then(|d| d.get("ok")) {
        Some(_) => data.and_then(|d| {
            d.get("problems")
                .and_then(Value::as_array)
                .and_then(|problems| string(problems.first()?, "message"))
        }),
        None => data
            .and_then(|d| string(d, "error"))
            .or_else(|| (!reason.is_empty()).then_some(reason)),
    };
    words.unwrap_or(fallback).into()
}

pub(crate) fn adjust_thread(client: &Client, link: &Connection, body: &str) -> Adjusted {
    let request = HttpRequest::post(format!("{}/api/actions/adjust_thread", link.endpoint))
        .header("X-API-Key", &link.key)
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(5))
        .body(body.as_bytes().to_vec());
    let Ok(response) = crate::transport::send(client, &request) else {
        return Adjusted::Unknown(None);
    };
    let status = response.status();
    let reason = response.reason().to_owned();
    let data = response
        .read_to_end_limited(8 * 1024 * 1024)
        .ok()
        .and_then(|bytes| json(std::str::from_utf8(&bytes).ok()?));
    let data = data.as_ref();
    let ok = data.and_then(|d| d.get("ok")).and_then(Value::as_bool);
    match status {
        200 if ok == Some(true) => data
            .and_then(|d| string(d.get("data")?.get("thread")?, "id"))
            .filter(|id| !id.trim().is_empty())
            .map_or(Adjusted::Unknown(None), |id| Adjusted::Done(id.into())),
        200 if ok == Some(false) => Adjusted::Refused(call_words(data, &reason, NOT_STARTED)),
        400 | 401 | 403 | 404 | 409 | 422 if ok != Some(true) => {
            Adjusted::Refused(call_words(data, &reason, NOT_STARTED))
        }
        _ => {
            let words = data.and_then(|d| {
                d.get("problems")
                    .and_then(Value::as_array)
                    .and_then(|problems| string(problems.first()?, "message"))
                    .or_else(|| string(d, "error"))
            });
            Adjusted::Unknown(words.map(str::to_owned))
        }
    }
}

struct Start {
    profile: PathBuf,
    /// What `adjust_thread` is asked.
    body: String,
    earlier: Option<Attempt>,
    text: String,
}

impl Start {
    fn delete(client: &Client, session: &crate::app::Session, thread: &str) {
        let body = object([("id", thread.into()), ("deleted", true.into())]).to_string();
        adjust_thread(client, &session.link, &body);
    }
}

impl navigation::Request for Start {
    type Output = Started;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &crate::app::Session) -> navigation::Result<Started> {
        let attempt = match self.earlier {
            Some(earlier) if earlier.body == self.body => earlier,
            earlier => {
                // What was asked has changed since the lost answer: take that one back first.
                if let Some(old) = earlier {
                    match old
                        .key
                        .write(|| adjust_thread(client, &session.link, &old.body))
                    {
                        Adjusted::Done(id) => Self::delete(client, session, &id),
                        Adjusted::Refused(_) => {}
                        Adjusted::Unknown(words) => {
                            return Ok(Started::Unconfirmed(
                                old,
                                words.unwrap_or_else(|| UNCONFIRMED.into()),
                            ));
                        }
                    }
                }
                Attempt {
                    body: self.body,
                    key: WriteKey::default(),
                }
            }
        };
        let thread = match attempt
            .key
            .write(|| adjust_thread(client, &session.link, &attempt.body))
        {
            Adjusted::Done(id) => id,
            Adjusted::Refused(words) => return Ok(Started::Refused(words)),
            Adjusted::Unknown(words) => {
                return Ok(Started::Unconfirmed(
                    attempt,
                    words.unwrap_or_else(|| UNCONFIRMED.into()),
                ));
            }
        };
        // Saved where the conversation keeps what it sends, so a lost answer is checked there.
        let scope = session.scope(&thread);
        let key = new_key().ok();
        let record = Record {
            text: self.text,
            key,
        };
        let saved = record.key.is_some() && scope.save(&self.profile, &record).is_ok();
        let refused = match record.key.as_deref().filter(|_| saved) {
            None => SAVE_FAILED.to_owned(),
            Some(key) => match deliver(
                client,
                &session.link,
                &session.user,
                &thread,
                key,
                &record.text,
                false,
            ) {
                Receipt::Unknown => return Ok(Started::Open(thread)),
                Receipt::Sent => {
                    let _ = scope.clear(&self.profile);
                    return Ok(Started::Open(thread));
                }
                Receipt::Refused(words) => words,
                Receipt::Denied => NOT_SENT.to_owned(),
            },
        };
        let _ = scope.clear(&self.profile);
        Self::delete(client, session, &thread);
        Ok(Started::Refused(refused))
    }
}

impl State {
    pub(crate) fn on_new_page(&self) -> bool {
        matches!(
            self.navigation.places.history.current().page,
            Page::NewConversation { .. }
        )
    }

    /// The team the address names, once it is known.
    fn new_team(&self) -> (Option<&str>, Option<Team>) {
        let Page::NewConversation { team } = &self.navigation.places.history.current().page else {
            return (None, None);
        };
        let found = team.as_deref().and_then(|id| {
            let teams = self.sidebar.as_ref()?.data.teams();
            teams.into_iter().find(|t| t.id == id)
        });
        (team.as_deref(), found)
    }

    pub fn new_conversation(&mut self, tx: &mut Tx) {
        self.go(Page::NewConversation { team: None }.into(), tx);
    }

    pub(crate) fn open_new_conversation(&mut self, tx: &mut Tx) {
        self.clear_reader();
        let visit = self.navigation.places.next_new_visit();
        self.open_new_composer(PLACE, visit);
        tx.focus_when_shown(composer::FIELD, false);
    }

    /// Return in the box of a new conversation (`NewConversation`'s `onSend`).
    pub(crate) fn start_conversation(&mut self) {
        let Ok(session) = &self.status else { return };
        let Some(visit) = self.composer.new_visit() else {
            return;
        };
        let text = self.composer.text().trim_matches(js_space).to_owned();
        let people = self.sidebar.as_ref().and_then(|s| s.data.people());
        let loaded = people.is_some();
        let (team_id, team) = self.new_team();
        if team_id.is_some() && team.is_none() {
            let words = if loaded {
                "This team could not be found."
            } else {
                "The team isn't available yet."
            };
            self.composer.set_new_problem(Some(words.into()));
            return;
        }
        let everyone = people.map_or_else(Vec::new, |p| mention::mentionables(p, &session.user));
        let mentioned = mention::mentioned_in(&text, &everyone);
        if team.is_none() && mentioned.is_empty() {
            self.composer
                .set_new_problem(Some("@mention who should be in it.".into()));
            return;
        }
        let names: Vec<&str> = mentioned.iter().map(|(_, source)| &source[1..]).collect();
        let mut fields = vec![("title".into(), title_from(&text, &names).into())];
        if let Some(team) = &team {
            let host = object([("kind", "team".into()), ("id", team.id.as_str().into())]);
            fields.push(("host".into(), host));
        }
        let members: Vec<Value> = mentioned
            .iter()
            .filter(|(m, _)| !m.program)
            .map(|(m, _)| m.id.as_str().into())
            .collect();
        if !members.is_empty() {
            fields.push(("members".into(), Value::Array(members)));
        }
        let start = Start {
            profile: self.profile.clone(),
            body: Value::Object(fields.into_iter().collect()).to_string(),
            earlier: self.composer.new_attempt().cloned(),
            text,
        };
        let pending = self
            .commands
            .as_ref()
            .and_then(|commands| navigation::dispatch(commands, session, start));
        if pending.is_none() {
            self.composer.set_new_problem(Some(UNSENT.into()));
        }
        self.navigation.places.start_visit = visit;
        self.navigation.places.starting = pending;
    }

    pub(crate) fn poll_start(&mut self, tx: &mut Tx) -> bool {
        let Some(result) = Pending::poll(&mut self.navigation.places.starting, UNSENT) else {
            return false;
        };
        // What it says stands on the page it was asked from; a page opened since starts clean.
        let here = self.composer.new_visit() == Some(self.navigation.places.start_visit);
        match result {
            Ok(Started::Open(id)) => {
                if let Some(sidebar) = &mut self.sidebar {
                    sidebar.data.changed("conversations");
                }
                // Leaving `NewConversation` unmounts its focused box; the new thread starts unfocused.
                if here {
                    tx.blur();
                }
                self.replace_with(Route::conversation(id), tx);
            }
            Ok(Started::Refused(words)) if here => {
                self.composer.set_new_attempt(None);
                self.composer.set_new_problem(Some(words));
            }
            Ok(Started::Unconfirmed(attempt, words)) if here => {
                self.composer.set_new_attempt(Some(attempt));
                self.composer.set_new_problem(Some(words));
            }
            Err(words) if here => self.composer.set_new_problem(Some(words.into())),
            _ => {}
        }
        true
    }
}

/// Thread.tsx `NewConversation`, filling `base`.
pub fn view(state: &State, base: El) -> El {
    let t = theme();
    let team = state.new_team().1;
    let (meta, asks) = match &team {
        Some(team) => (
            format!("in {} · not sent yet", team.name),
            format!(
                "Everyone in {} can read it. Say what it is about; @mention who should answer, \
                 people and agents alike.",
                team.name
            ),
        ),
        None => (
            "not sent yet".to_owned(),
            "Say what it is about and @mention who should be in it, people and agents alike."
                .to_owned(),
        ),
    };
    let chip = marks::chip(marks::Chip::Quiet, "Thread").self_center();
    let title = page::head_title("New conversation");
    // app.css `.opened-note`: sixty digits wide.
    let measure = rune::text::measure("0", &[], t.t_body, None).0 * 60.;
    let note = text(format!(
        "{asks} Its first line becomes its title; you can change it later."
    ))
    .key("opened-note")
    .font(t.t_body)
    .color(t.ink_3)
    .wrap()
    .max_w(measure);
    base.child(page::detail_head([
        chip,
        title,
        marks::meta(meta).min_w(0.).shrink(),
    ]))
    .child(
        col()
            .grow(1.)
            .min_h(0.)
            .w_full()
            .padding(t.sp_6)
            .scroll(ScrollSpec::default())
            .child(note),
    )
    .children(
        state
            .composer
            .new_problem()
            .map(|said| compose::problem(said).key("new-problem")),
    )
    .child(crate::composer::view(state))
}

#[cfg(test)]
#[path = "new_tests.rs"]
mod tests;
