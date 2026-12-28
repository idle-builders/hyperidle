//! Setup.tsx `UserDialog` and `StartDialog` and Plugins.tsx `AddPluginDialog`: the dialogs over a
//! page. What a dialog lists is read from the page under it, so it keeps up while open; what is
//! typed stays here.

use super::page::About;
use super::words::{self, Pair};
use crate::design::controls::FieldBinding;
use crate::design::{content::js_space, controls, page, surfaces, theme};
use crate::load::{Answer, Call, Load};
use crate::route::{Page, Route};
use crate::workflows::words::{Choice, Often, WEEK, cron_of, cron_words, offered};
use crate::{
    State,
    navigation::{self, Pending},
    reader::{object, string},
};
use rune::{El, Key, KeyEvent, TextEdit, Tx, col, el, row, text};
use rune_json::Value;

const FAILED: &str = "That did not work.";
const OFTEN: [(Often, &str); 3] = [
    (Often::Day, "day"),
    (Often::Week, "week"),
    (Often::Month, "month"),
];

pub(crate) struct Open {
    /// Which opening this is: a late answer says nothing in a later one.
    visit: u64,
    focused: bool,
    problem: Option<String>,
    form: Form,
}

enum Form {
    User(Box<User>),
    Start(Start),
    Plugin(Plugin),
}

/// Where an added plugin comes from, with what its field says of each.
#[derive(Clone, Copy, Default, PartialEq)]
enum From {
    #[default]
    Git,
    Folder,
    Zip,
}

impl From {
    const ALL: [Self; 3] = [Self::Git, Self::Folder, Self::Zip];

    fn words(self) -> [&'static str; 3] {
        match self {
            Self::Git => [
                "A git address",
                "https://github.com/owner/repository",
                "The address of the repository the plugin is in.",
            ],
            Self::Folder => [
                "A folder",
                "/path/to/the/plugin",
                "A folder on the computer HyperIdle runs on.",
            ],
            Self::Zip => [
                "A zip file",
                "/path/to/the/plugin.zip",
                "A zip file on the computer HyperIdle runs on.",
            ],
        }
    }
}

struct Plugin {
    from: From,
    at: TextEdit,
    /// The team's name: the page's it was opened from, until another is picked.
    team: String,
}

/// Adding someone and editing someone are the same form.
struct User {
    adding: bool,
    name: TextEdit,
    what: TextEdit,
    discipline: TextEdit,
    /// Who a new agent works for, once one is picked.
    picked: Option<String>,
    /// Every document, for the disciplines they are marked with.
    documents: Load,
    /// The list of disciplines under the field is open, and which of them the arrows are on.
    listing: bool,
    chosen: Option<usize>,
}

impl User {
    fn pick_discipline(&mut self, value: &str) {
        self.discipline = TextEdit::new(value);
        self.discipline.focused = true;
        self.listing = false;
        self.chosen = None;
    }
}

#[derive(Default)]
struct Start {
    /// Reasons whose switch changed, in the order they first did, and whether each is now paused.
    paused: Vec<(String, bool)>,
    times: Vec<Time>,
    /// `event`, or `event:state`, in the order picked.
    events: Vec<String>,
    name: TextEdit,
}

struct Time {
    often: Often,
    day: &'static str,
    time: TextEdit,
}

impl Time {
    fn cron(&self) -> String {
        let time = controls::clock(&self.time.text);
        cron_of(
            self.often,
            self.day,
            time.as_deref().unwrap_or(&self.time.text),
        )
    }
}

/// A change sent from a dialog. It is done with even after the dialog is gone.
pub(crate) struct Writing {
    visit: u64,
    page: Option<u64>,
    after: After,
    pending: Pending<Answer>,
}

enum After {
    /// The new agent's page.
    Added,
    /// The page reads again and the dialog closes.
    Saved,
    /// The added plugin's page, for the team picked.
    Plugin { team: String },
    /// As `Saved`, then the document made for a new reason: one of `before` is no new one.
    Reasons { before: Vec<String> },
}

/// An object of the fields a change has.
fn fields(fields: Vec<(&str, Value)>) -> Value {
    Value::Object(
        fields
            .into_iter()
            .map(|(key, value)| (key.into(), value))
            .collect(),
    )
}

fn trimmed(field: &TextEdit) -> &str {
    field.text.trim_matches(js_space)
}

/// JavaScript's `||`: empty is null.
fn or_null(said: &str) -> Value {
    if said.is_empty() {
        Value::Null
    } else {
        said.into()
    }
}

fn event_key(choice: &Choice) -> String {
    match choice.state {
        Some(state) => format!("{}:{state}", choice.event),
        None => choice.event.to_owned(),
    }
}

/// Adds `picked`, or takes it away if it is there.
fn flip(all: &mut Vec<String>, picked: String) {
    match all.iter().position(|had| *had == picked) {
        Some(at) => drop(all.remove(at)),
        None => all.push(picked),
    }
}

/// The disciplines that hold what is typed, as a browser narrows a datalist.
fn matching(all: &[String], typed: &str) -> Vec<String> {
    let typed = typed.to_lowercase();
    all.iter()
        .filter(|d| d.to_lowercase().contains(&typed))
        .cloned()
        .collect()
}

fn owners(team: &str, yours: bool) -> Vec<String> {
    let you = yours.then(|| "You".to_owned());
    you.into_iter().chain([team.to_owned()]).collect()
}

impl Open {
    pub(crate) fn is_plugin(&self) -> bool {
        matches!(self.form, Form::Plugin(_))
    }
}

impl State {
    fn open_dialog(&mut self, form: Form) {
        self.navigation.dialog = Some(Box::new(Open {
            visit: crate::work::next_rev(),
            focused: false,
            problem: None,
            form,
        }));
    }

    fn read_documents(&self) -> Option<Load> {
        let session = self.status.as_ref().ok()?;
        let input = object([("inTree", true.into())]);
        Some(super::page::start(
            &self.wake,
            session,
            "search_documents",
            input,
            &[],
        ))
    }

    fn open_user_dialog(&mut self, adding: bool, about: Option<&About>) {
        let Some(documents) = self.read_documents() else {
            return;
        };
        let field = |said: Option<&str>| TextEdit::new(said.unwrap_or_default());
        self.open_dialog(Form::User(Box::new(User {
            adding,
            name: field(about.map(|a| a.name.as_str())),
            what: field(about.map(|a| a.what.as_str())),
            discipline: field(about.map(|a| a.discipline.as_str())),
            picked: None,
            documents,
            listing: false,
            chosen: None,
        })));
    }

    /// People.tsx `AddSomeone`, from the team page.
    pub(crate) fn add_someone(&mut self) {
        // A press on the button that is already answered keeps what was typed.
        if !matches!(self.user_form(), Some(u) if u.adding) {
            self.open_user_dialog(true, None);
        }
    }

    /// `Add a plugin`, from the team page.
    pub(crate) fn add_plugin(&mut self, team: String) {
        if self
            .navigation
            .dialog
            .as_deref()
            .is_some_and(Open::is_plugin)
        {
            return;
        }
        self.open_dialog(Form::Plugin(Plugin {
            from: From::default(),
            at: TextEdit::default(),
            team,
        }));
    }

    fn plugin_form(&mut self) -> Option<&mut Plugin> {
        match &mut self.navigation.dialog.as_deref_mut()?.form {
            Form::Plugin(plugin) => Some(plugin),
            _ => None,
        }
    }

    pub(crate) fn edit_person(&mut self) {
        if matches!(self.user_form(), Some(u) if !u.adding) {
            return;
        }
        let clock = self.clock();
        let Ok(session) = &self.status else {
            return;
        };
        if let Some(about) = self.navigation.person.about(&session.user, clock) {
            self.open_user_dialog(false, Some(&about));
        }
    }

    /// The start dialog of the page's agent, or what you are told about on your own.
    pub(crate) fn open_start(&mut self) {
        let start = |d: &Open| matches!(d.form, Form::Start(_));
        if !self.navigation.dialog.as_deref().is_some_and(start) {
            self.open_dialog(Form::Start(Start::default()));
        }
    }

    fn user_form(&mut self) -> Option<&mut User> {
        match &mut self.navigation.dialog.as_deref_mut()?.form {
            Form::User(user) => Some(user),
            Form::Start(_) | Form::Plugin(_) => None,
        }
    }

    fn start_form(&mut self) -> Option<&mut Start> {
        match &mut self.navigation.dialog.as_deref_mut()?.form {
            Form::Start(start) => Some(start),
            Form::User(_) | Form::Plugin(_) => None,
        }
    }

    /// Cancel, Escape and a press outside. An address that asked for the dialog no longer does.
    pub(crate) fn close_dialog(&mut self, tx: &mut Tx) {
        if self.navigation.dialog.take().is_some_and(|d| d.focused) {
            // Do not let Rune move focus to a neighbouring page button when the form disappears.
            tx.blur();
        }
        let here = &self.navigation.places.history.current().page;
        if let Page::Person { id, open: Some(_) } = here {
            let plain = Route::person(id.clone());
            self.replace_with(plain, tx);
        }
    }

    fn show_problem(&mut self, problem: &str) {
        if let Some(open) = &mut self.navigation.dialog {
            open.problem = Some(problem.to_owned());
        }
    }

    fn send(&mut self, action: &'static str, input: Value, after: After) {
        let Some(visit) = self.navigation.dialog.as_ref().map(|d| d.visit) else {
            return;
        };
        let sent = self.status.as_ref().ok().and_then(|session| {
            if action == "edit_plugin" {
                return Some(crate::plugins::edit(session, self.wake.clone(), &input));
            }
            navigation::dispatch(self.commands.as_ref()?, session, Call(action, input))
        });
        match sent {
            Some(pending) => self.navigation.places.dialog_writes.push(Writing {
                visit,
                after,
                page: self.navigation.person.visit(),
                pending,
            }),
            None => self.show_problem(navigation::UNSENT),
        }
    }

    /// The form's submit: the accent button, or Return in a field.
    fn submit_dialog(&mut self, tx: &mut Tx) {
        if !self.navigation.same_session(&self.status) {
            return self.suspend_screens();
        }
        match self.navigation.dialog.as_deref().map(|d| &d.form) {
            Some(Form::User(user)) if user.adding => self.submit_new(),
            Some(Form::User(_)) => self.submit_edit(),
            Some(Form::Start(_)) => self.submit_start(tx),
            Some(Form::Plugin(_)) => self.submit_plugin(),
            None => {}
        }
    }

    fn submit_plugin(&mut self) {
        let Some((_, _, users)) = self.navigation.team.adding() else {
            return;
        };
        let teams = crate::plugins::teams(users);
        let Some(form) = self.plugin_form() else {
            return;
        };
        let at = trimmed(&form.at).to_owned();
        if at.is_empty() {
            return self.show_problem("Say where the plugin is.");
        }
        let from = form.from;
        let Some(team) = teams.into_iter().find(|t| t.name == form.team) else {
            return self.show_problem("Pick a team to install the plugin for.");
        };
        let (kind, field) = match from {
            From::Git => ("git", "url"),
            From::Folder => ("folder", "path"),
            From::Zip => ("zip", "path"),
        };
        let scope = object([("kind", "team".into()), ("teamId", team.id.as_str().into())]);
        let source = object([
            ("kind", kind.into()),
            (field, at.as_str().into()),
            ("scope", scope),
        ]);
        let after = After::Plugin { team: team.name };
        self.send("edit_plugin", object([("source", source)]), after);
    }

    fn submit_new(&mut self) {
        let Ok(session) = &self.status else {
            return;
        };
        let you = session.user.clone();
        let Some((team, yours, _)) = self.navigation.team.adding() else {
            return;
        };
        let team = team.to_owned();
        let Some(user) = self.user_form() else {
            return;
        };
        user.listing = false;
        if trimmed(&user.name).is_empty() {
            return self.show_problem("A name, please.");
        }
        let choices = owners(&team, yours);
        let mine = user
            .picked
            .as_ref()
            .filter(|p| choices.contains(p))
            .unwrap_or(&choices[0])
            == "You";
        let discipline = trimmed(&user.discipline);
        let mut fields = vec![
            ("kind", "ai".into()),
            ("name", trimmed(&user.name).into()),
            ("what", or_null(trimmed(&user.what))),
        ];
        if !discipline.is_empty() {
            fields.push(("discipline", discipline.into()));
        }
        fields.push(("teams", Value::Array(vec![team.as_str().into()])));
        if mine {
            fields.push(("ownerUserId", you.as_str().into()));
        }
        fields.push(("identity", "".into()));
        let input = self::fields(fields);
        self.send("edit_user", input, After::Added);
    }

    fn submit_edit(&mut self) {
        let clock = self.clock();
        let Ok(session) = &self.status else {
            return;
        };
        let Some(about) = self.navigation.person.about(&session.user, clock) else {
            return;
        };
        let Some(user) = self.user_form() else {
            return;
        };
        user.listing = false;
        let name = trimmed(&user.name);
        if name.is_empty() {
            return self.show_problem("A name, please.");
        }
        let mut fields = vec![("id", about.id.as_str().into())];
        if name != about.name {
            fields.push(("name", name.into()));
        }
        fields.push(("what", or_null(trimmed(&user.what))));
        fields.push(("discipline", or_null(trimmed(&user.discipline))));
        let input = self::fields(fields);
        self.send("edit_user", input, After::Saved);
    }

    fn submit_start(&mut self, tx: &mut Tx) {
        let Some(facts) = self.navigation.person.reasons() else {
            return;
        };
        let Some(start) = self.start_form() else {
            return;
        };
        let change: Vec<Value> = start
            .paused
            .iter()
            .map(|(id, paused)| object([("id", id.as_str().into()), ("paused", (*paused).into())]))
            .collect();
        if !facts.agent {
            let add = start.events.iter().map(|key| {
                // A person has no filter: the event's own name is what is followed.
                let event = key.split(':').next().unwrap_or(key);
                object([("event", event.into())])
            });
            let follows = object([
                ("add", Value::Array(add.collect())),
                ("change", Value::Array(change)),
            ]);
            let input = object([("id", facts.id.as_str().into()), ("follows", follows)]);
            return self.send("edit_user", input, After::Saved);
        }
        let name = trimmed(&start.name).to_owned();
        let fresh = !(start.times.is_empty() && start.events.is_empty());
        if fresh && name.is_empty() {
            return self.show_problem(
                "Name what these reasons make it do; that is the document it reads.",
            );
        }
        // A reason is a routine: a one-step workflow.
        let routine = |step: Vec<(&str, Value)>| {
            let who = object([
                ("type", "agent".into()),
                ("agentId", facts.id.as_str().into()),
            ]);
            let step = std::iter::once(("who", who))
                .chain(step)
                .chain([("prompt", "".into())]);
            object([
                ("teamId", facts.team.as_str().into()),
                ("name", name.as_str().into()),
                ("steps", Value::Array(vec![fields(step.collect())])),
            ])
        };
        let events = start.events.iter().map(|key| {
            let (event, state) = match key.split_once(':') {
                Some((event, state)) => (event, Some(state)),
                None => (key.as_str(), None),
            };
            let filter = state.map(|state| ("filter", object([("state", state.into())])));
            routine(
                std::iter::once(("event", event.into()))
                    .chain(filter)
                    .collect(),
            )
        });
        let times = start
            .times
            .iter()
            .map(|t| routine(vec![("schedule", t.cron().into())]));
        let add: Vec<Value> = events.chain(times).collect();
        if add.is_empty() && change.is_empty() {
            self.navigation.person.reload_view();
            return self.close_dialog(tx);
        }
        let mut fields = Vec::new();
        if !add.is_empty() {
            fields.push(("add", Value::Array(add)));
        }
        if !change.is_empty() {
            fields.push(("change", Value::Array(change)));
        }
        let input = self::fields(fields);
        self.send(
            "edit_workflow",
            input,
            After::Reasons {
                before: facts.workflows,
            },
        );
    }

    /// Takes the answers to what dialogs sent, shown or not.
    pub(crate) fn poll_dialog_writes(&mut self, tx: &mut Tx) -> bool {
        let mut done = Vec::new();
        self.navigation.places.dialog_writes.retain_mut(|w| {
            let Some(answer) = w.pending.try_answer(navigation::UNSENT) else {
                return true;
            };
            let after = std::mem::replace(&mut w.after, After::Saved);
            done.push((w.visit, w.page, after, answer));
            false
        });
        let changed = !done.is_empty();
        for (visit, page, after, answer) in done {
            let same_page = page.is_some() && page == self.navigation.person.visit();
            let shown = self
                .navigation
                .dialog
                .as_ref()
                .is_some_and(|d| d.visit == visit);
            let data = match answer {
                Err(unsent) => {
                    if shown {
                        self.show_problem(unsent);
                    }
                    continue;
                }
                // The server did not answer: the old dialog stays as it is.
                Ok(None) => continue,
                Ok(Some(Err(why))) => {
                    if same_page {
                        self.navigation.person.reload_view();
                    }
                    if shown {
                        self.show_problem(why.as_deref().unwrap_or(FAILED));
                    }
                    continue;
                }
                Ok(Some(Ok(data))) => data,
            };
            // Success closes the page's current dialog. Only the submitting form hears a refusal.
            if same_page {
                self.navigation.person.reload_view();
                self.close_dialog(tx);
            }
            match after {
                After::Added => {
                    if let Some(id) = data.get("user").and_then(|u| string(u, "id")) {
                        self.go(Route::person(id), tx);
                    }
                }
                After::Saved => {}
                After::Plugin { team } => {
                    if let Some(id) = string(&data, "id") {
                        let to = Page::Plugin {
                            id: id.into(),
                            team: Some(team),
                        };
                        self.go(to.into(), tx);
                    }
                }
                After::Reasons { before } => {
                    if same_page {
                        self.navigation.person.reload_workflows();
                    }
                    let made = data
                        .as_array()
                        .unwrap_or_default()
                        .iter()
                        .find(|w| !before.iter().any(|id| string(w, "id") == Some(id)))
                        .and_then(|w| w.get("steps")?.as_array()?.first())
                        .and_then(|step| string(step, "documentId"))
                        .filter(|id| !id.is_empty());
                    if let Some(id) = made {
                        let to = Page::Document {
                            id: id.into(),
                            edit: true,
                        };
                        self.go(to.into(), tx);
                    }
                }
            }
        }
        changed
    }

    pub(crate) fn poll_dialog(&mut self) -> bool {
        let Ok(session) = &self.status else {
            return false;
        };
        let Some(Form::User(user)) = self.navigation.dialog.as_deref_mut().map(|d| &mut d.form)
        else {
            return false;
        };
        user.documents.reconnect(&session.link);
        user.documents.poll()
    }
}

/// The open dialog, to lie over the whole window.
pub(crate) fn view(state: &State) -> Option<El> {
    let open = state.navigation.dialog.as_deref()?;
    let dialog = match &open.form {
        Form::User(user) => user_dialog(state, user, open.problem.as_deref()),
        Form::Start(start) => start_dialog(state, start, open.problem.as_deref()),
        Form::Plugin(plugin) => plugin_dialog(state, plugin, open.problem.as_deref()),
    }?;
    Some(dialog.on_focus_within_change(|s: &mut State, focused, _| {
        if let Some(d) = &mut s.navigation.dialog {
            d.focused = focused;
        }
    }))
}

fn dialog(
    title: &str,
    sub: &str,
    done: &str,
    aside: Option<El>,
    problem: Option<&str>,
    body: Vec<El>,
) -> El {
    surfaces::dialog(
        surfaces::Dialog {
            title,
            sub,
            done,
            aside,
            problem,
            body,
        },
        State::close_dialog,
        State::submit_dialog,
    )
}

/// A text field of the old form: no hint in it, and Return sends the form.
fn line(
    edit: &TextEdit,
    key: &str,
    label: &str,
    bind: impl for<'a> Fn(&'a mut State) -> Option<&'a mut TextEdit> + Copy + 'static,
) -> El {
    controls::unhinted(controls::input(edit, key, label))
        .bind_field(bind)
        .on_submit(State::submit_dialog)
}

fn user_dialog(state: &State, user: &User, problem: Option<&str>) -> Option<El> {
    let you = state.status.as_ref().ok()?.user.clone();
    let about = if user.adding {
        None
    } else {
        Some(state.navigation.person.about(&you, state.clock())?)
    };
    let team = user
        .adding
        .then(|| state.navigation.team.adding())
        .flatten();
    let documents = user
        .documents
        .data()
        .and_then(Value::as_array)
        .unwrap_or_default();
    let disciplines = match team {
        Some((_, _, users)) => words::disciplines_of(users.iter().chain(documents)),
        None => words::disciplines_of(state.navigation.person.listed().chain(documents)),
    };
    let agent = about.as_ref().is_none_or(|a| a.agent);
    let me = about.as_ref().is_some_and(|a| a.me);

    let offered = matching(&disciplines, &user.discipline.text);
    let listing = user.listing && user.discipline.focused && !offered.is_empty();
    let chosen = user.chosen.filter(|&at| listing && at < offered.len());

    let name = controls::field(
        "Name",
        [line(&user.name, "dlg-name", "Name", |s| {
            s.user_form().map(|u| &mut u.name)
        })],
    );
    let label = if me {
        "What you do"
    } else if agent {
        "What it does"
    } else {
        "What they do"
    };
    let what = controls::field(
        label,
        [line(&user.what, "dlg-what", label, |s| {
            s.user_form().map(|u| &mut u.what)
        })],
    );
    let input = line(&user.discipline, "dlg-discipline", "Discipline", |s| {
        s.user_form().map(|u| &mut u.discipline)
    })
    .role("combobox")
    .expanded(listing)
    .on_focus_lost(|s: &mut State, _| {
        if let Some(u) = s.user_form() {
            u.listing = false;
            u.chosen = None;
        }
    })
    .on_input_change(|s: &mut State, _| {
        if let Some(u) = s.user_form() {
            u.listing = true;
            u.chosen = None;
        }
    })
    .on_input_press(|s: &mut State, _, _| {
        if let Some(u) = s.user_form() {
            u.listing = true;
        }
        false
    });
    let input = if listing {
        input.controls("suggestions")
    } else {
        input
    };
    let input = match chosen {
        Some(i) => input.active_descendant(format!("dlg-offer-{i}")),
        None => input,
    };
    let count = offered.len();
    let selected = chosen.map(|i| offered[i].clone());
    let input = input.on_input_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
        let Some(u) = s.user_form() else {
            return false;
        };
        match event.key {
            Key::Down if !listing => u.listing = true,
            Key::Down if count > 0 => u.chosen = Some(chosen.map_or(0, |at| (at + 1) % count)),
            Key::Up if listing => {
                u.chosen = Some(chosen.map_or(count - 1, |at| (at + count - 1) % count));
            }
            Key::Escape if listing => {
                u.listing = false;
                u.chosen = None;
            }
            Key::Enter => {
                let Some(value) = &selected else { return false };
                u.pick_discipline(value);
            }
            _ => return false,
        }
        if let Some(i) = u.chosen {
            tx.scroll_into_view_in("suggestions", format!("dlg-offer-{i}"));
        }
        true
    });
    let hint = if agent {
        "Its craft. It gets the documents marked with the same discipline, and no others marked \
         with a different one."
    } else {
        "Your craft, such as Design or Support."
    };
    let list = listing.then(|| {
        surfaces::suggestions(
            "dlg-discipline",
            offered.iter().enumerate().map(|(i, discipline)| {
                let pick = discipline.clone();
                surfaces::suggestion(format!("dlg-offer-{i}"), discipline, chosen == Some(i))
                    .on_press(move |s: &mut State| {
                        if let Some(u) = s.user_form() {
                            u.pick_discipline(&pick);
                        }
                    })
            }),
        )
    });
    let field = match disciplines.is_empty() {
        true => input,
        false => surfaces::listed(input, user.discipline.focused),
    };
    let discipline = controls::field(
        "Discipline",
        [
            col().w_full().child(field).children(list),
            controls::field_hint(hint),
        ],
    );
    let mut body = vec![name, what, discipline];
    if let (true, Some((team, yours, _))) = (agent && user.adding, team) {
        let choices = owners(team, yours);
        let picked = user.picked.as_ref().filter(|p| choices.contains(p));
        let picked = picked.unwrap_or(&choices[0]);
        let seg =
            controls::seg("Works for").children(choices.iter().enumerate().map(|(i, choice)| {
                let pick = choice.clone();
                controls::seg_button(format!("dlg-for-{i}"), choice, choice == picked).on_press(
                    move |s: &mut State| {
                        if let Some(u) = s.user_form() {
                            u.picked = Some(pick.clone());
                        }
                    },
                )
            }));
        let hint = "A team: anyone in it can hand it work and change how it is set up.";
        body.push(controls::field(
            "Works for",
            [seg, controls::field_hint(hint)],
        ));
    }
    if let Some(about) = &about {
        let edited = about.edited.as_deref();
        let like = if agent {
            ", like its skills and memory"
        } else {
            ""
        };
        let hint = match edited {
            Some(edited) => format!("Opens as a document{like}. {edited}"),
            None => format!("Opens as a document{like}."),
        };
        let said = if agent {
            format!("Who {} is and how it works", about.name)
        } else {
            "What agents should know when they work with you".to_owned()
        };
        let link = page::doc_link("dlg-file", &said).on_press(State::open_own_file);
        body.push(controls::field(
            if agent { "Instructions" } else { "About you" },
            [link, controls::field_hint(&hint)],
        ));
    }
    let title = match &about {
        Some(about) if about.me => "Edit yourself".to_owned(),
        Some(about) => format!("Edit {}", about.name),
        None => "Add someone".to_owned(),
    };
    let sub = match &about {
        Some(about) if about.me => "What everyone in the team sees of you.",
        Some(_) => "What everyone sees, and how it is set up.",
        None => "An agent. It shows up in the team like everyone else.",
    };
    let aside = user
        .adding
        .then(|| controls::field_hint("Its instructions are a document. You write them next."));
    let done = if user.adding { "Add" } else { "Save" };
    Some(dialog(&title, sub, done, aside, problem, body))
}

fn start_dialog(state: &State, start: &Start, problem: Option<&str>) -> Option<El> {
    let facts = state.navigation.person.reasons()?;
    let agent = facts.agent;
    let have: Vec<&str> = facts.rows.iter().map(|r| r.what.as_str()).collect();
    let choices = offered(agent, &have);
    let fresh = !(start.times.is_empty() && start.events.is_empty());
    let t = theme();

    let reach = col().children(
        facts
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| reason(start, i, r)),
    );
    let mut parts = Vec::new();
    if agent {
        parts.push(controls::field_sub("At a time", true));
        parts.extend(
            start
                .times
                .iter()
                .enumerate()
                .map(|(i, time)| time_row(i, time)),
        );
        if !start.times.is_empty() {
            let said: Vec<String> = start.times.iter().map(|t| cron_words(&t.cron())).collect();
            parts.push(controls::field_hint(&said.join(" · ")).key("dlg-times"));
        }
        parts.push(
            surfaces::quiet("dlg-add-time", "Add a time").on_press(|s: &mut State| {
                if let Some(start) = s.start_form() {
                    start.times.push(Time {
                        often: Often::Week,
                        day: "Monday",
                        time: TextEdit::new("08:00"),
                    });
                }
            }),
        );
        parts.push(controls::field_sub("When something happens", false));
    }
    let mut events = col()
        .gap(t.sp_2)
        .children(choices.iter().map(|(about, does)| {
            let chips = does.iter().map(|choice| {
                let key = event_key(choice);
                let on = start.events.contains(&key);
                controls::chip(format!("dlg-event-{key}"), choice.words, on).on_press(
                    move |s: &mut State| {
                        if let Some(start) = s.start_form() {
                            flip(&mut start.events, key.clone());
                        }
                    },
                )
            });
            controls::events_row(about, chips)
        }));
    if choices.is_empty() {
        events = events.child(controls::field_hint("You are told about all of these."));
    }
    parts.push(events);
    let (first, sees) = if agent {
        ("Any one of these starts it. ", facts.name.as_str())
    } else {
        ("", "you")
    };
    parts.push(controls::field_hint(&format!(
        "{first}Things that happen count anywhere {sees} can see."
    )));
    let label = if agent { "Start when" } else { "Tell me when" };
    let mut more = vec![controls::field(label, parts)];
    if agent {
        let name = line(&start.name, "dlg-reason-name", "Name", |s| {
            s.start_form().map(|f| &mut f.name)
        })
        .placeholder("What it does, in a few words", controls::hint_ink());
        more.push(controls::field("Name", [name]));
        more.push(controls::field(
            "What to do",
            [
                controls::field_fixed("A document with this name. You write it next."),
                controls::field_hint(&format!(
                    "{} reads it every time one of the reasons starts it.",
                    facts.name
                )),
            ],
        ));
    }
    let head = if agent { "Add reasons" } else { "More reasons" };
    let part = surfaces::dialog_part(head, more);
    let title = if agent {
        format!("When {} starts working", facts.name)
    } else {
        "What you are told about".to_owned()
    };
    let sub = if agent {
        "A list of reasons. Any one of them starts it."
    } else {
        "A set of reasons. Each one sends you a notification under the bell."
    };
    let done = if agent && fresh { "Add" } else { "Save" };
    Some(dialog(&title, sub, done, None, problem, vec![reach, part]))
}

fn plugin_dialog(state: &State, form: &Plugin, problem: Option<&str>) -> Option<El> {
    let (_, _, users) = state.navigation.team.adding()?;
    let [_, placeholder, hint] = form.from.words();
    let sources = From::ALL.iter().enumerate().map(|(i, from)| {
        let from = *from;
        let key = format!("dlg-from-{i}");
        controls::seg_button(key, from.words()[0], form.from == from).on_press(
            move |s: &mut State| {
                if let Some(form) = s.plugin_form() {
                    form.from = from;
                }
            },
        )
    });
    let at = line(&form.at, "dlg-where", "Where", |s| {
        s.plugin_form().map(|f| &mut f.at)
    })
    .placeholder(placeholder, controls::hint_ink());
    let teams = crate::plugins::teams(users)
        .into_iter()
        .enumerate()
        .map(|(i, team)| {
            let name = team.name.clone();
            let key = format!("dlg-team-{i}");
            controls::seg_button(key, &team.name, form.team == team.name).on_press(
                move |s: &mut State| {
                    if let Some(form) = s.plugin_form() {
                        form.team = name.clone();
                    }
                },
            )
        });
    let body = vec![
        controls::field("From", [controls::seg("From").children(sources)]),
        controls::field("Where", [at, controls::field_hint(hint)]),
        controls::field(
            "For",
            [
                controls::seg("For").children(teams),
                controls::field_hint("A plugin's agents join the team it is added for."),
            ],
        ),
    ];
    Some(dialog(
        "Add a plugin",
        "A plugin adds ready-made agents, skills, reasons to start and services. Everything it \
         adds is yours to change.",
        "Add",
        None,
        problem.filter(|p| !p.is_empty()),
        body,
    ))
}

/// A reason already there: built in, or a switch.
fn reason(start: &Start, i: usize, pair: &Pair) -> El {
    let side = match &pair.id {
        Some(id) if !pair.fixed => {
            let paused = start
                .paused
                .iter()
                .find(|(had, _)| had == id)
                .map_or(pair.paused, |(_, paused)| *paused);
            let id = id.clone();
            controls::fact_switch(format!("dlg-switch-{id}"), "", !paused)
                .label(pair.what.clone())
                .on_press(move |s: &mut State| {
                    if let Some(start) = s.start_form() {
                        match start.paused.iter_mut().find(|(had, _)| *had == id) {
                            Some((_, now)) => *now = !paused,
                            None => start.paused.push((id.clone(), !paused)),
                        }
                    }
                })
        }
        _ => text("always").font(theme().t_meta).color(theme().ink_2),
    };
    surfaces::reach_row(i == 0, &pair.what, &pair.why, el().child(side))
}

fn time_row(i: usize, time: &Time) -> El {
    let t = theme();
    let said = |words: &str| text(words.to_owned()).font(t.t_body).color(t.ink_2);
    let change = move |s: &mut State, change: &dyn Fn(&mut Time)| {
        if let Some(time) = s.start_form().and_then(|f| f.times.get_mut(i)) {
            change(time);
        }
    };
    let often = OFTEN
        .iter()
        .find(|(often, _)| *often == time.often)
        .map_or("week", |(_, name)| name);
    let how_often = controls::form_select(
        format!("dlg-often-{i}"),
        "How often",
        often,
        &OFTEN.map(|(_, name)| (name, name)),
        false,
        State::submit_dialog,
        move |s: &mut State, picked, _| {
            if let Some((often, _)) = OFTEN.iter().find(|(_, name)| *name == picked) {
                change(s, &|time| time.often = *often);
            }
        },
    );
    let mut parts = vec![said("Every"), how_often];
    if time.often == Often::Week {
        parts.push(said("on"));
        parts.push(controls::form_select(
            format!("dlg-day-{i}"),
            "Day",
            time.day,
            &WEEK.map(|day| (day, day)),
            false,
            State::submit_dialog,
            move |s: &mut State, picked, _| {
                if let Some(day) = WEEK.iter().find(|day| **day == picked) {
                    change(s, &|time| time.day = day);
                }
            },
        ));
    }
    parts.push(said("at"));
    let key = format!("dlg-time-{i}");
    let clock = controls::unhinted(controls::input(&time.time, &key, "Time"))
        .bind_field(move |s: &mut State| {
            s.start_form()
                .and_then(|f| f.times.get_mut(i))
                .map(|t| &mut t.time)
        })
        .on_submit(State::submit_dialog);
    parts.push(controls::time::<State>(&time.time, &key, clock));
    parts.push(
        controls::in_x(format!("dlg-remove-{i}"), "Remove this time").on_press(
            move |s: &mut State| {
                if let Some(f) = s.start_form()
                    && i < f.times.len()
                {
                    f.times.remove(i);
                }
            },
        ),
    );
    row()
        .key(format!("dlg-time-row-{i}"))
        .w_full()
        .items_center()
        .gap(t.sp_2)
        .children(parts)
}

#[cfg(test)]
#[path = "dialogs_tests.rs"]
mod tests;
