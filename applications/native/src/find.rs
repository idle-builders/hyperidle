use crate::design::controls::{button, input};
use crate::{
    State,
    local::{Connection, json},
    reader::{Failure, Query, Window},
};
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{fmt::Write as _, time::Duration};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Category {
    Conversation,
    Work,
    Document,
    App,
}

impl Category {
    fn meta(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Conversation => ("conversations", "Conversation", "Untitled conversation"),
            Self::Work => ("work", "Work", "Untitled task"),
            Self::Document => ("documents", "Knowledge", "Untitled document"),
            Self::App => ("apps", "App", "Untitled app"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Conversation(String, Option<String>),
    Work(String),
    Document(String),
}

#[derive(Debug, PartialEq)]
pub struct Hit {
    category: Category,
    target: Target,
    title: String,
    snippet: String,
}

impl Hit {
    fn key(&self) -> String {
        let prefix = self.category.meta().0;
        match &self.target {
            Target::Conversation(id, msg) => {
                format!("{prefix}-{id}-{}", msg.as_deref().unwrap_or(""))
            }
            Target::Work(id) | Target::Document(id) => format!("{prefix}-{id}-"),
        }
    }

    #[cfg(test)]
    pub fn window(&self) -> Query {
        match &self.target {
            Target::Conversation(id, msg) => Query::Window(
                id.clone(),
                msg.clone().map_or(Window::Latest, Window::Match),
            ),
            Target::Work(id) | Target::Document(id) => Query::Window(id.clone(), Window::Latest),
        }
    }

    fn parse(value: &Value) -> Option<Self> {
        let string = |key| value.get(key)?.as_str().map(str::to_owned);
        let id = string("id").filter(|id| !id.is_empty())?;
        let message = match value.get("matchedMessageId")? {
            Value::Null => None,
            value => Some(value.as_str().filter(|id| !id.is_empty())?.to_owned()),
        };
        Some(Self {
            category: Category::Conversation,
            target: Target::Conversation(id, message),
            title: string("title")?,
            snippet: string("snippet")?,
        })
    }
}

pub fn load(client: &Client, link: &Connection, query: &str) -> Result<Vec<Hit>, Failure> {
    let mut url = format!("{}/api/search?q=", link.endpoint);
    for byte in query.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").unwrap();
        }
    }
    let response = client
        .send(
            &Request::get(url)
                .header("X-API-Key", &link.key)
                .timeout(Duration::from_secs(5)),
        )
        .map_err(|_| Failure::Other)?;
    match response.status() {
        200 => {}
        401 | 403 => return Err(Failure::Denied),
        _ => return Err(Failure::Other),
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Failure::Other)?;
    let data = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(Failure::Other)?;
    parse_hits(&data)
}

fn parse_hits(data: &Value) -> Result<Vec<Hit>, Failure> {
    let mut hits = Vec::new();
    for source in ["conversations", "work", "documents", "apps"] {
        let rows = data
            .get(source)
            .and_then(Value::as_array)
            .ok_or(Failure::Other)?;
        for value in rows {
            if source == "conversations" {
                hits.push(Hit::parse(value).ok_or(Failure::Other)?);
                continue;
            }
            let str_field = |v: &Value, k| v.get(k).and_then(Value::as_str).map(str::to_owned);
            let id = str_field(value, "id")
                .filter(|id| !id.is_empty())
                .ok_or(Failure::Other)?;
            let (title, snippet) = (
                str_field(value, "title").ok_or(Failure::Other)?,
                str_field(value, "snippet").ok_or(Failure::Other)?,
            );
            let (category, target) = match source {
                "work" => (Category::Work, Target::Work(id)),
                "documents" => (Category::Document, Target::Document(id)),
                "apps" => match str_field(value, "kind").as_deref() {
                    Some("document") => {
                        match value.get("on") {
                            None | Some(Value::Null) => {}
                            Some(on)
                                if matches!(
                                    str_field(on, "kind").as_deref(),
                                    Some("thread" | "task")
                                ) && str_field(on, "id").is_some_and(|s| !s.is_empty()) => {}
                            _ => return Err(Failure::Other),
                        }
                        (Category::App, Target::Document(id))
                    }
                    Some("message") => {
                        let on = value.get("on").ok_or(Failure::Other)?;
                        if str_field(on, "kind").as_deref() != Some("thread") {
                            return Err(Failure::Other);
                        }
                        let thread_id = str_field(on, "id")
                            .filter(|s| !s.is_empty())
                            .ok_or(Failure::Other)?;
                        (Category::App, Target::Conversation(thread_id, Some(id)))
                    }
                    _ => return Err(Failure::Other),
                },
                _ => return Err(Failure::Other),
            };
            hits.push(Hit {
                category,
                target,
                title,
                snippet,
            });
        }
    }
    Ok(hits)
}

#[derive(Default)]
pub struct Find {
    pub active: bool,
    pub(crate) ask: Option<(crate::draft::Scope, String)>,
    edit: TextEdit,
    submitted: Option<String>,
    result: Option<Result<Vec<Hit>, Failure>>,
    return_to: Option<String>,
}

impl Find {
    pub fn can_go_back(&self) -> bool {
        self.return_to.is_some()
    }

    pub(crate) fn return_target(&self) -> Option<String> {
        self.return_to.clone()
    }

    pub fn set_return(&mut self, key: String) {
        self.return_to = Some(key);
    }

    pub fn clear_return(&mut self) {
        self.return_to = None;
    }

    pub(crate) fn ask_initial_text(&self) -> String {
        if self.edit.preedit().is_none() {
            self.edit.text.trim().to_owned()
        } else {
            String::new()
        }
    }

    pub(crate) fn blur(&mut self) {
        self.edit.focused = false;
    }

    pub fn active_query(&self) -> Option<&str> {
        self.active
            .then(|| {
                self.submitted
                    .as_deref()
                    .filter(|submitted| self.query() == Some(*submitted))
            })
            .flatten()
    }

    pub fn purge(&mut self) {
        self.result = None;
        self.submitted = None;
    }

    fn query(&self) -> Option<&str> {
        let query = self.edit.text.trim();
        (self.edit.preedit().is_none() && (1..=200).contains(&query.encode_utf16().count()))
            .then_some(query)
    }

    pub fn finish(&mut self, query: String, result: Result<Vec<Hit>, Failure>, tx: &mut Tx) {
        if !self.active || self.submitted.as_deref() != Some(&query) {
            return;
        }
        if let Some(id) = self.return_to.take()
            && result
                .as_ref()
                .is_ok_and(|hits| hits.iter().any(|hit| hit.key() == id))
            && self.query() == Some(&query)
        {
            let key = format!("find-hit-{id}");
            tx.focus(key.clone(), false);
            tx.scroll_into_view(key);
        }
        self.result = Some(result);
    }
}

impl State {
    fn submit_find(&mut self) {
        let Some(query) = self.find.query().map(str::to_owned) else {
            self.find.purge();
            return;
        };
        self.find.result = None;
        self.find.submitted = Some(query.clone());
        self.navigate(Query::Find(query));
    }

    pub fn show_find(&mut self, tx: &mut Tx) {
        self.navigation.reset();
        self.find.active = true;
        tx.clear_text_selection();
        tx.focus("find-query", false);
        if self.find.query().is_some() {
            self.submit_find();
        } else {
            self.find.clear_return();
            self.navigate(Query::Recent);
        }
    }

    fn open_find_hit(&mut self, id: String, target: Target, tx: &mut Tx) {
        match target {
            Target::Work(task_id) => {
                if self.open_find_work(task_id, id, tx) {
                    self.find.active = false;
                    self.find.purge();
                }
            }
            Target::Document(doc_id) => {
                if self.open_find_document(doc_id, id, tx) {
                    self.find.active = false;
                    self.find.purge();
                }
            }
            Target::Conversation(thread_id, message) => {
                tx.clear_text_selection();
                tx.focus("back-to-find", false);
                self.find.active = false;
                self.find.purge();
                self.find.set_return(id);
                let mode = message.map_or(Window::Latest, Window::Match);
                self.navigate(Query::Window(thread_id, mode));
            }
        }
    }
}

pub fn view(state: &State, base: El) -> El {
    let find = &state.find;
    let mut base = base
        .child(
            button("close-find", "All conversations").on_press(|s: &mut State, tx: &mut Tx| {
                s.find = Find::default();
                s.navigate(Query::Recent);
                tx.focus("open-find", false);
            }),
        )
        .child(
            row()
                .gap(8.)
                .child(
                    input(
                        &find.edit,
                        "find-query",
                        "Find work, knowledge and conversations",
                    )
                    .on_edit(|s: &mut State| &mut s.find.edit)
                    .on_input_change(|s: &mut State, _| {
                        s.find.purge();
                        s.find.clear_return();
                    })
                    .on_submit(|s: &mut State, _| s.submit_find()),
                )
                .child(button("submit-find", "Search").on_press(|s: &mut State| s.submit_find())),
        );
    base = base.child(button("ask-from-find", "Ask an agent or program").on_press(State::open_ask));
    let mut results = col().gap(8.).w_full();
    let status = match (&find.submitted, &find.result) {
        (Some(query), result) if find.query() == Some(query) => match result {
            None => "Searching…",
            Some(Err(Failure::Denied)) => "Search access unavailable.",
            Some(Err(_)) => "Search unavailable. Try again.",
            Some(Ok(hits)) if hits.is_empty() => "No matches.",
            Some(Ok(hits)) => {
                for hit in hits {
                    let id = hit.key();
                    let target = hit.target.clone();
                    let (_, kind, untitled) = hit.category.meta();
                    let title = if hit.title.is_empty() {
                        untitled
                    } else {
                        &hit.title
                    };
                    let label = format!("{kind} · {title}");
                    results = results.child(
                        col()
                            .gap(3.)
                            .child(button(format!("find-hit-{id}"), &label).on_press(
                                move |s: &mut State, tx: &mut Tx| {
                                    s.open_find_hit(id.clone(), target.clone(), tx);
                                },
                            ))
                            .child(
                                text(hit.snippet.clone())
                                    .color(Color::srgb(0x282622))
                                    .wrap(),
                            ),
                    );
                }
                ""
            }
        },
        _ if find.edit.text.trim().encode_utf16().count() > 200 => "Use 200 characters or fewer.",
        _ => "",
    };
    if !status.is_empty() {
        base = base.child(text(status).color(Color::srgb(0x655e53)).wrap());
    }
    base.child(
        col()
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(results),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_sources_and_exact_app_message() {
        let hits = parse_hits(&json(r#"{"conversations":[{"id":"t","title":"Thread","snippet":"hit","matchedMessageId":"m"}],"work":[{"id":"w","title":"Work","snippet":"task"}],"documents":[{"id":"d","title":"Doc","snippet":"text"}],"apps":[{"kind":"document","id":"a","title":"App Doc","snippet":"doc","on":{"kind":"task","id":"w"}},{"kind":"message","id":"m","title":"App","snippet":"metadata","on":{"kind":"thread","id":"t"}}]}"#).unwrap()).unwrap();
        assert_eq!(hits.len(), 5);
        assert_eq!(
            hits[4].window(),
            Query::Window("t".into(), Window::Match("m".into()))
        );
        // Conversation hit and app message hit on the same thread+message keep distinct keys.
        assert_ne!(hits[0].key(), hits[4].key());
        assert_ne!(hits[2].key(), hits[3].key());
        // Rejects malformed app document `on`.
        assert!(parse_hits(&json(r#"{"conversations":[],"work":[],"documents":[],"apps":[{"kind":"document","id":"a","title":"App","snippet":"s","on":{"kind":"bogus","id":"x"}}]}"#).unwrap()).is_err());
    }

    #[test]
    fn rune_find_back_focus_and_denial_across_categories() {
        use crate::{
            app::Command, app::Session, local::Connection, navigation::Destination, reader::Output,
        };
        use rune::{Env, Key, KeyEvent, Mods, Runtime};
        use std::{io::Write, net::TcpListener, path::PathBuf, sync::mpsc, thread};

        let (commands, jobs) = mpsc::channel();
        let state = State {
            look: Default::default(),
            lost: false,
            navigation: Default::default(),
            messages: Default::default(),
            profile: PathBuf::new(),
            status: Ok(Session {
                link: Connection {
                    workspace: "w".into(),
                    boot: "b".into(),
                    endpoint: crate::local::Endpoint::Local(1),
                    key: "k".into(),
                },
                user: "u".into(),
            }),
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: Some(commands),
            reader: Default::default(),
            find: Default::default(),
            conversation: Default::default(),
            tasks: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            delivery: None,
            updates: None,
        };
        let focused = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.focused && !e.exiting)
                .and_then(|e| e.key)
        };
        let deliver_find = |rt: &mut Runtime<State>, res: Result<Vec<Hit>, Failure>| {
            let Command::Read(_, Query::Find(_), reply) = jobs.try_recv().unwrap() else {
                panic!()
            };
            reply.send(res.map(Output::Found)).unwrap();
            rt.update(|s, tx| assert!(s.poll_reader(tx)));
            rt.frame(1. / 60.);
        };
        let hits = || {
            parse_hits(&json(r#"{"conversations":[{"id":"t","title":"Thread","snippet":"hit","matchedMessageId":"m"}],"work":[{"id":"w","title":"Work","snippet":"task"}],"documents":[{"id":"d","title":"Doc","snippet":"text"}],"apps":[{"kind":"message","id":"m","title":"App","snippet":"meta","on":{"kind":"thread","id":"t"}}]}"#).unwrap()).unwrap()
        };
        let esc = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };

        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| {
            s.find.edit = TextEdit::new("hit");
            s.show_find(tx);
        });
        deliver_find(&mut rt, Ok(hits()));
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("find-hit-apps-t-m"))
        );

        // Work hit -> Escape returns to Find and restores focus to exact hit.
        rt.update(|s, tx| s.open_find_hit("work-w-".into(), Target::Work("w".into()), tx));
        rt.frame(1. / 60.);
        assert_eq!(
            (rt.state.navigation.destination, focused(&rt).as_deref()),
            (Destination::Work, Some("work-list"))
        );
        let _ = jobs.try_recv().unwrap();
        rt.key(esc.clone());
        rt.frame(1. / 60.);
        deliver_find(&mut rt, Ok(hits()));
        assert_eq!(focused(&rt).as_deref(), Some("find-hit-work-w-"));

        // Knowledge 422 denial focuses knowledge-back, hides empty notice; Escape -> Find denial focuses find-query.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        rt.state.status.as_mut().unwrap().link.endpoint =
            crate::local::Endpoint::Local(listener.local_addr().unwrap().port());
        let server = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let _ = crate::inbox::tests::read_http(&mut s);
            let b = r#"{"ok":false,"problems":[{"code":"not_found","message":"nope"}]}"#;
            write!(s, "HTTP/1.1 422 Unprocessable Entity\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len()).unwrap();
            let _ = s.flush();
        });
        rt.update(|s, tx| s.open_find_hit("documents-d-".into(), Target::Document("d".into()), tx));
        let Command::Screen(session, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(
            &Client::with_config(
                rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None),
            ),
            &session,
            &|| true,
        );
        server.join().unwrap();
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(focused(&rt).as_deref(), Some("knowledge-back"));
        assert!(
            !rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("knowledge-empty"))
        );

        rt.key(esc);
        rt.frame(1. / 60.);
        deliver_find(&mut rt, Err(Failure::Denied));
        assert_eq!(focused(&rt).as_deref(), Some("find-query"));
        assert!(!rt.state.find.can_go_back());

        // Suspending screens clears return_to so Home screens never hijack Back to Find.
        rt.update(|s, tx| s.open_find_hit("work-w-".into(), Target::Work("w".into()), tx));
        let _ = jobs.try_recv().unwrap();
        rt.update(|s, _| s.suspend_screens());
        assert!(!rt.state.find.can_go_back());
    }

    #[test]
    fn find_parses_title_only_rejects_empty_and_expires_or_drops_stale_results() {
        assert!(Hit::parse(&json(r#"{"id":"s","title":"T","snippet":"S"}"#).unwrap()).is_none());
        let title_only = Hit::parse(
            &json(r#"{"id":"s","title":"Day 7","snippet":"Day 7","matchedMessageId":null}"#)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            title_only.window(),
            Query::Window("s".into(), Window::Latest)
        );
        assert!(
            Hit::parse(
                &json(r#"{"id":"s","title":"T","snippet":"S","matchedMessageId":""}"#).unwrap()
            )
            .is_none()
        );

        let mut find = Find {
            active: true,
            edit: TextEdit::new("Day 7"),
            submitted: Some("Day 7".into()),
            ..Default::default()
        };
        assert_eq!(find.active_query(), Some("Day 7"));
        find.finish("Day 7".into(), Ok(vec![title_only]), &mut Tx::default());
        assert!(matches!(find.result, Some(Ok(ref hits)) if hits.len() == 1));
        find.finish("Day 7".into(), Err(Failure::Denied), &mut Tx::default());
        assert_eq!(find.result, Some(Err(Failure::Denied)));
        find.purge();
        assert_eq!(find.active_query(), None);
        find.finish("Day 7".into(), Ok(vec![]), &mut Tx::default());
        assert_eq!(find.result, None);
    }
}
