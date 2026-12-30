//! The `edit_plugin` presses of a plugin's page and dialog, and where each answer leads.

use crate::load::{self, Answer};
use crate::local::json;
use crate::reader::string;
use crate::route::{Page, Removed, Route};
use crate::transport::Request;
use crate::{
    State,
    app::Session,
    navigation::{self, Pending},
    transport,
};
use rune::Tx;
use serde_json::Value;
use std::time::Duration;

/// The server may have to clone a plugin before it answers.
const PATIENCE: Duration = Duration::from_secs(300);

/// Sends one `edit_plugin` beside all other requests, so that none waits for a slow one.
pub(crate) fn edit(session: &Session, wake: Option<rune::Waker>, input: &Value) -> Pending<Answer> {
    let request = Request::post(format!("{}/api/actions/edit_plugin", session.link.endpoint))
        .header("X-API-Key", &session.link.key)
        .header("Content-Type", "application/json")
        .timeout(PATIENCE)
        .body(input.to_string().into_bytes());
    navigation::apart(wake, move || {
        let reply = transport::send(&transport::client(), &request).ok()?;
        let reason = reply.reason().to_owned();
        let bytes = reply.read_to_end_limited(8 * 1024 * 1024).ok()?;
        answer(&reason, &bytes)
    })
}

/// As `load::read`, but with every reason of a refusal, as the old page joins them.
fn answer(reason: &str, bytes: &[u8]) -> Answer {
    let body = json(std::str::from_utf8(bytes).ok()?)?;
    if body.get("ok").and_then(Value::as_bool) != Some(false) {
        return load::read(reason, bytes);
    }
    let problems = body.get("problems")?.as_array()?;
    let said: Vec<&str> = problems
        .iter()
        .filter_map(|p| string(p, "message"))
        .collect();
    Some(Err(Some(said.join(" "))))
}

/// What a press changes besides the reading of the page.
pub(crate) enum Press {
    /// Switch off, switch on, or a plugin's version put back.
    Change,
    Install {
        team: String,
    },
    Remove {
        team: String,
        removed: Removed,
    },
    Undo {
        team: String,
    },
}

/// A change under way. It goes where it leads even after the page was left.
pub(crate) struct Writing {
    visit: Option<u64>,
    press: Press,
    pending: Pending<Answer>,
}

/// Where the old app's `/teams/<name>` leads; without a name, the conversations.
pub(super) fn team_route(name: &str) -> Route {
    if name.is_empty() {
        Page::Conversations.into()
    } else {
        Page::Team { name: name.into() }.into()
    }
}

impl State {
    /// Sends one press. The page's problem line clears, and two presses send two.
    pub(crate) fn change_plugin(&mut self, press: Press, input: Value) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        let visit = self.navigation.plugins.open.as_mut().map(|open| {
            open.problem = None;
            open.visit
        });
        if let Ok(session) = &self.status {
            let pending = edit(session, self.wake.clone(), &input);
            self.navigation.places.plugin_writes.push(Writing {
                visit,
                press,
                pending,
            });
        }
    }

    pub(crate) fn poll_plugin_writes(&mut self, tx: &mut Tx) -> bool {
        let mut done = Vec::new();
        let mut waiting = Vec::new();
        for write in std::mem::take(&mut self.navigation.places.plugin_writes) {
            match write.pending.try_answer(navigation::UNSENT) {
                Some(answer) => done.push((write.visit, write.press, answer)),
                None => waiting.push(write),
            }
        }
        self.navigation.places.plugin_writes = waiting;
        let changed = !done.is_empty();
        for (visit, press, answer) in done {
            let here = self
                .navigation
                .plugins
                .open
                .as_mut()
                .filter(|open| Some(open.visit) == visit);
            // The server did not answer: the old page stays as it is.
            let Ok(Some(answer)) = answer else {
                continue;
            };
            if let Some(open) = here {
                if let Err(why) = &answer {
                    open.problem = why.clone();
                }
                open.plugins.reload();
                open.users.reload();
            }
            match (press, answer) {
                (Press::Install { team }, Ok(data)) => {
                    if let Some(id) = string(&data, "id") {
                        let to = Page::Plugin {
                            id: id.into(),
                            team: Some(team),
                        };
                        self.replace_with(to.into(), tx);
                    }
                }
                (Press::Remove { team, removed }, Ok(_)) => {
                    if self.go(team_route(&team), tx) {
                        self.navigation.places.history.set_removed(removed);
                    }
                }
                // The line goes whatever the server said, as the old Undo.
                (Press::Undo { team }, _) => {
                    // Coming back from another page already starts fresh reads.
                    let to = team_route(&team);
                    let here = self.navigation.places.history.current().page == to.page;
                    self.replace_with(to, tx);
                    if here {
                        self.navigation.team.reload_plugins();
                    }
                }
                _ => {}
            }
        }
        changed
    }
}
