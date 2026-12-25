use super::*;
use crate::asks::{self, Kind, Page};
use crate::design::controls::{Css, button};

const REQUESTS_UNAVAILABLE: &str = "Requests unavailable. Try again.";

struct Loaded {
    task_id: String,
    older: bool,
    page: Page,
}

#[derive(Default)]
pub(super) struct Panel {
    task_id: Option<String>,
    older: bool,
    page: Option<Page>,
    pending: Option<Pending<Loaded>>,
    notice: Option<&'static str>,
}

fn relevant(item: &asks::Item, detail: &TaskDetail) -> bool {
    let id = item.cursor.message_id.trim();
    !id.is_empty()
        && item.thread_id == detail.thread_id
        && detail.review_message_id.as_deref() != Some(id)
        && match item.kind {
            Kind::Questionnaire => true,
            Kind::Review => item.task_id.as_deref() == Some(detail.task.id.as_str()),
        }
}

struct Load {
    task_id: String,
    before: Option<asks::Cursor>,
}

impl Request for Load {
    type Output = Loaded;
    fn run(self, _: &Client, session: &Session) -> navigation::Result<Loaded> {
        let page = asks::list_requests(&session.link, 20, self.before.as_ref())
            .map_err(|_| REQUESTS_UNAVAILABLE)?;
        if let Some(before) = &self.before
            && (page.next.as_ref() == Some(before)
                || page.items.iter().any(|item| &item.cursor == before))
        {
            return Err(REQUESTS_UNAVAILABLE);
        }
        Ok(Loaded {
            task_id: self.task_id,
            older: self.before.is_some(),
            page,
        })
    }
}

impl State {
    fn load_work_requests(&mut self, older: bool) {
        if self.navigation.destination != Destination::Work {
            return;
        }
        if !self.navigation.same_session(&self.status) {
            self.suspend_screens();
            return;
        }
        let p = &mut self.navigation.work;
        if p.planning.is_some() || p.pending.is_some() || p.requests.pending.is_some() {
            return;
        }
        let Some(task_id) = p.task_id() else {
            return;
        };
        let before = if older {
            if p.requests.task_id.as_deref() != Some(task_id.as_str()) {
                return;
            }
            let Some(cursor) = p.requests.page.as_ref().and_then(|p| p.next.clone()) else {
                return;
            };
            Some(cursor)
        } else {
            None
        };
        p.requests.notice = None;
        if let (Ok(session), Some(commands)) = (&self.status, &self.commands) {
            p.requests.pending = navigation::dispatch(
                commands,
                session,
                Load {
                    task_id: task_id.clone(),
                    before,
                },
            );
        }
        if p.requests.pending.is_none() {
            p.requests.task_id = Some(task_id);
            p.requests.older = false;
            p.requests.page = None;
            p.requests.notice = Some(REQUESTS_UNAVAILABLE);
        }
    }
}

pub(super) fn poll(p: &mut super::Panel) -> bool {
    let Some(result) = Pending::poll(&mut p.requests.pending, REQUESTS_UNAVAILABLE) else {
        return false;
    };
    let current = p.task_id();
    match result {
        Ok(loaded) if current.as_deref() == Some(loaded.task_id.as_str()) => {
            p.requests.task_id = Some(loaded.task_id);
            p.requests.older = loaded.older;
            p.requests.page = Some(loaded.page);
            p.requests.notice = None;
        }
        Ok(_) => {}
        Err(message) => {
            p.requests.task_id = current;
            p.requests.older = false;
            p.requests.page = None;
            p.requests.notice = Some(message);
        }
    }
    true
}

pub(super) fn view(p: &super::Panel, detail: &TaskDetail) -> El {
    let busy = p.requests.pending.is_some() || p.writing();
    let same_task = p.requests.task_id.as_deref() == Some(detail.task.id.as_str());
    let mut body = col().w_full().gap(6.).child(
        button("work-requests", "Open requests in conversation")
            .off(busy)
            .focusable(!busy)
            .on_press(|s: &mut State, _: &mut Tx| s.load_work_requests(false)),
    );
    if same_task && let Some(message) = p.requests.notice {
        body = body.child(muted(message));
    }
    if same_task && let Some(page) = &p.requests.page {
        body = body.child(muted(
            "Questions belong to this conversation. Reviews name this task.",
        ));
        if p.requests.older {
            body = body.child(
                button("work-requests-newest", "Newest requests")
                    .off(busy)
                    .focusable(!busy)
                    .on_press(|s: &mut State, _: &mut Tx| s.load_work_requests(false)),
            );
        }
        let mut seen = HashSet::new();
        for item in page.items.iter().filter(|item| relevant(item, detail)) {
            let id = item.cursor.message_id.trim();
            if !seen.insert(id) {
                continue;
            }
            let kind = match item.kind {
                Kind::Questionnaire => "Question",
                Kind::Review => "Review",
            };
            let title = item.title.trim();
            let label = if title.is_empty() {
                kind.into()
            } else {
                format!("{kind} · {title}")
            };
            body = body.child(
                crate::you::route_button(format!("work-request-{id}"), &label, &item.thread_id, id)
                    .off(p.writing()),
            );
        }
        if seen.is_empty() {
            body = body.child(muted("No matching requests on this page."));
        }
        if page.next.is_some() {
            body = body.child(
                button("work-requests-older", "Older requests")
                    .off(busy)
                    .focusable(!busy)
                    .on_press(|s: &mut State, _: &mut Tx| s.load_work_requests(true)),
            );
        }
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Command;
    use rune::{Env, Runtime};
    use std::{net::TcpListener, thread};

    fn td(id: &str, rev: &str) -> TaskDetail {
        let r = format!(
            r#"{{"task":{{"id":"{id}","teamId":"team","ownerAgentId":null,"title":"Ship","doneWhen":[],"state":"review","threadId":"th","reviewMessageId":{rev},"reasons":[]}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}}}}"#
        );
        TaskDetail::parse(&json(&r).unwrap(), id).unwrap()
    }
    fn has(rt: &Runtime<State>, k: &str) -> bool {
        rt.elements()
            .iter()
            .any(|e| !e.exiting && e.key.as_deref() == Some(k))
    }
    fn client() -> Client {
        Client::with_config(rune_http::ClientConfig::new().proxy(rune_http::ProxyConfig::None))
    }
    fn item(id: &str, kind: Kind, task: Option<&str>) -> asks::Item {
        asks::Item {
            thread_id: "th".into(),
            cursor: asks::Cursor {
                created_at: "2026-01-01T00:00:00Z".into(),
                message_id: id.into(),
            },
            kind,
            sender_id: "u".into(),
            title: "Ask".into(),
            task_id: task.map(Into::into),
        }
    }

    #[test]
    fn questions_are_conversation_scoped_reviews_require_exact_task_and_skip_link() {
        let d = td("t1", r#""linked""#);
        let mut q = item("question", Kind::Questionnaire, Some("other"));
        assert!(relevant(&q, &d) && !relevant(&item("  ", Kind::Questionnaire, None), &d));
        assert!(!relevant(&item("linked", Kind::Questionnaire, None), &d));
        assert!(!relevant(&item("r", Kind::Review, Some("other")), &d));
        assert!(!relevant(&item("r", Kind::Review, None), &d));
        assert!(relevant(&item("r", Kind::Review, Some("t1")), &d));
        assert!(!relevant(&item("linked", Kind::Review, Some("t1")), &d));
        q.thread_id = "elsewhere".into();
        assert!(!relevant(&q, &d));
    }

    #[test]
    fn wire_fetches_one_bounded_page_with_explicit_cursor_and_refuses_denial() {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ln.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            for (st, body) in [
                (
                    "403 Forbidden",
                    r#"{"ok":false,"problems":[{"code":"forbidden"}]}"#,
                ),
                (
                    "200 OK",
                    r#"{"ok":true,"data":{"items":[{"threadId":"th","createdAt":"2026-01-01","messageId":"older-message","kind":"questionnaire","senderId":"a","title":"Loop","taskId":null}],"next":{"createdAt":"2026-01-01","messageId":"older-message"}}}"#,
                ),
            ] {
                let (mut s, _) = ln.accept().unwrap();
                let req = super::super::tests::read_http(&mut s);
                assert!(
                    req.starts_with("POST /api/reads/list_requests ")
                        && req.contains("\"limit\":20")
                        && req.contains("\"before\":")
                );
                super::super::tests::write_http(&mut s, st, body);
            }
        });
        let mut session = super::super::tests::state().0.status.unwrap();
        session.link.endpoint = crate::local::Endpoint::Local(port);
        let cur = asks::Cursor {
            created_at: "2026-01-01".into(),
            message_id: "older-message".into(),
        };
        for _ in 0..2 {
            let req = Load {
                task_id: "t1".into(),
                before: Some(cur.clone()),
            };
            assert!(req.run(&client(), &session).is_err());
        }
        srv.join().unwrap();
    }

    fn seed_task(rt: &mut Runtime<State>, jobs: &std::sync::mpsc::Receiver<Command>, id: &str) {
        rt.update(|s, tx| {
            s.you.open = false;
            s.open_work(tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.selected = Some(id.into());
            s.navigation.work.detail = Some(td(id, "null"));
        });
    }

    #[test]
    fn requests_are_on_demand_deduplicated_and_ignore_stale_task_replies() {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ln.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let (mut s, _) = ln.accept().unwrap();
            let _ = super::super::tests::read_http(&mut s);
            super::super::tests::write_http(
                &mut s,
                "200 OK",
                r#"{"ok":true,"data":{"items":[{"threadId":"th","createdAt":"2026-01-01T00:00:01Z","messageId":"dup","kind":"questionnaire","senderId":"a","title":"One","taskId":null},{"threadId":"th","createdAt":"2026-01-01T00:00:00Z","messageId":"dup","kind":"questionnaire","senderId":"a","title":"Two","taskId":null}],"next":null}}"#,
            );
        });
        let (mut state, jobs) = super::super::tests::state();
        state.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        seed_task(&mut rt, &jobs, "t1");
        rt.frame(1. / 60.);
        assert!(has(&rt, "work-requests") && jobs.try_recv().is_err());
        rt.update(|s, _| {
            let r = &mut s.navigation.work.requests;
            r.task_id = Some("t1".into());
            r.older = true;
            let q = item("dup", Kind::Questionnaire, None);
            r.page = Some(Page {
                items: vec![q, item("dup", Kind::Questionnaire, None)],
                next: None,
            });
        });
        rt.frame(1. / 60.);
        let dups = rt
            .elements()
            .iter()
            .filter(|e| !e.exiting && e.key.as_deref() == Some("work-request-dup"))
            .count();
        assert!(dups == 1 && has(&rt, "work-requests-newest"));
        rt.update(|s, _| {
            let saved = s.commands.take();
            s.load_work_requests(false);
            s.commands = saved;
        });
        assert!(rt.state.navigation.work.requests.page.is_none());
        rt.update(|s, _| {
            s.load_work_requests(false);
            s.load_work_requests(false);
        });
        let Command::Screen(sess, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        assert!(jobs.try_recv().is_err());
        rt.frame(1. / 60.);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("work-requests") && !e.focusable)
        );
        rt.update(|s, _| {
            s.navigation.work.selected = Some("t2".into());
            s.navigation.work.detail = Some(td("t2", "null"));
        });
        job(&client(), &sess, &|| true);
        rt.update(|s, tx| {
            let _ = s.poll_work(tx);
        });
        rt.frame(1. / 60.);
        assert!(!has(&rt, "work-request-dup"));
        srv.join().unwrap();
    }

    fn focused(rt: &Runtime<State>) -> Option<String> {
        rt.elements()
            .into_iter()
            .find(|e| e.focused && !e.exiting)
            .and_then(|e| e.key)
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).expect(key);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
    }

    fn made_by(id: &str, step: &str) -> TaskDetail {
        let raw = format!(
            r#"{{"task":{{"id":"{id}","teamId":"team","ownerAgentId":null,"title":"Ship","doneWhen":[],"state":"accepted","threadId":"th","workflowId":"right","workflowStepId":{step},"reasons":[]}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}}}}"#
        );
        TaskDetail::parse(&json(&raw).unwrap(), id).unwrap()
    }

    /// Opens the workflow of a task made by `step`, with `rows` as the server's fresh answer.
    fn open_workflow_from_task(step: &str, status: &'static str, rows: &str) -> Runtime<State> {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let (mut state, jobs) = super::super::tests::state();
        state.status.as_mut().unwrap().link.endpoint =
            crate::local::Endpoint::Local(ln.local_addr().unwrap().port());
        let mut rt = Runtime::new(state, crate::view, (940., 1100.), Env::new(false, 2.));
        seed_task(&mut rt, &jobs, "t1");
        let detail = made_by("t1", step);
        rt.update(|s, _| s.navigation.work.detail = Some(detail));
        rt.frame(1.);
        click(&mut rt, "work-open-workflow");
        let Command::Screen(sess, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let body = format!(r#"{{"ok":true,"data":[{rows}]}}"#);
        let srv = thread::spawn(move || {
            let mut sock = ln.accept().unwrap().0;
            assert!(
                super::super::tests::read_http(&mut sock).contains("/api/actions/search_workflows")
            );
            super::super::tests::write_http(&mut sock, status, &body);
        });
        job(&client(), &sess, &|| true);
        srv.join().unwrap();
        rt.update(|s, tx| {
            s.poll_routines(tx);
        });
        rt.frame(1.);
        rt.frame(1.);
        rt
    }

    fn texts(rt: &Runtime<State>, part: &str) -> Vec<String> {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.text)
            .filter(|t| t.contains(part))
            .collect()
    }

    const RIGHT: &str = r#"{"id":"right","name":"Release","paused":false,"steps":[{"id":"plan","who":{"type":"program","program":"codex"}},{"id":"build","who":{"type":"program","program":"claude"}}]}"#;

    #[test]
    fn originating_workflow_is_reloaded_focused_by_id_and_titled_once() {
        // Same-named workflows first, enough to push the right one below the fold.
        let rows = (0..30)
            .map(|i| format!(r#"{{"id":"w{i}","name":"Release","paused":false,"steps":[]}},"#))
            .collect::<String>()
            + RIGHT;
        let rt = open_workflow_from_task(r#""build""#, "200 OK", &rows);
        assert_eq!(focused(&rt).as_deref(), Some("workflow-source-right"));
        let rect = |key: &str| {
            let mut all = rt.elements().into_iter();
            all.find(|e| e.key.as_deref() == Some(key)).unwrap().rect
        };
        let (title, list) = (rect("workflow-source-right"), rect("workflows-list"));
        assert!(
            title[1] >= list[1] && title[1] + title[3] <= list[1] + list[3],
            "{title:?} is outside {list:?}"
        );
        let titles = texts(&rt, "Release");
        assert_eq!(titles.len(), 31, "{titles:?}");
        assert_eq!(texts(&rt, "Release · Step"), ["Release · Step 2 · Enabled"]);
    }

    #[test]
    fn removed_originating_step_is_named_as_unavailable() {
        // The database clears a removed step's id and keeps the workflow's.
        for step in ["null", r#""gone""#] {
            let rt = open_workflow_from_task(step, "200 OK", RIGHT);
            assert_eq!(focused(&rt).as_deref(), Some("workflow-source-right"));
            assert_eq!(
                texts(&rt, "Release"),
                ["Release · Original step unavailable · Enabled"],
                "{step}"
            );
        }
    }

    #[test]
    fn removed_or_unreadable_originating_workflow_focuses_refresh() {
        let other = r#"{"id":"wrong","name":"Release","paused":false,"steps":[]}"#;
        for (status, notice) in [
            ("200 OK", "The originating workflow is unavailable."),
            (
                "403 Forbidden",
                "Workflows unavailable. Refresh to check current state.",
            ),
        ] {
            let rt = open_workflow_from_task(r#""build""#, status, other);
            assert_eq!(focused(&rt).as_deref(), Some("workflows-refresh"));
            assert_eq!(texts(&rt, "unavailable"), [notice]);
        }
    }

    #[test]
    fn originating_workflow_ignores_unrelated_tasks_drafts_saves_and_stale_clicks() {
        let (state, jobs) = super::super::tests::state();
        let mut rt = Runtime::new(state, crate::view, (940., 1100.), Env::new(false, 2.));
        seed_task(&mut rt, &jobs, "t1");
        rt.frame(1.);
        assert!(!has(&rt, "work-open-workflow"));

        // Each change lands after the button was drawn, so the click itself must refuse.
        let changes: [(&str, fn(&mut State)); 6] = [
            ("unchanged", |_| {}),
            ("draft", |s| s.navigation.work.edit.text = "Keep me".into()),
            ("saving", |s| s.navigation.work.saving = true),
            ("other task", |s| {
                s.navigation.work.selected = Some("t2".into());
                s.navigation.work.detail = Some(made_by("t2", r#""build""#));
            }),
            ("other source", |s| {
                s.navigation.work.detail = Some(made_by("t1", r#""plan""#))
            }),
            ("other user", |s| {
                s.status.as_mut().unwrap().user = "other".into()
            }),
        ];
        for (name, change) in changes {
            let (state, jobs) = super::super::tests::state();
            let mut rt = Runtime::new(state, crate::view, (940., 1100.), Env::new(false, 2.));
            seed_task(&mut rt, &jobs, "t1");
            rt.update(|s, _| s.navigation.work.detail = Some(made_by("t1", r#""build""#)));
            rt.frame(1.);
            let (x, y) = rt.find("work-open-workflow").unwrap();
            change(&mut rt.state);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1. / 60.);
            let opened = rt.state.navigation.destination == Destination::Workflows;
            assert_eq!(opened, name == "unchanged", "{name}");
            assert_eq!(jobs.try_recv().is_ok(), opened, "{name}");
            if name == "draft" {
                assert_eq!(rt.state.navigation.work.edit.text, "Keep me");
            }
        }
    }

    #[test]
    fn task_outcome_and_open_conversation_roundtrip() {
        let (state, jobs) = super::super::tests::state();
        let mut rt = Runtime::new(state, crate::view, (920., 880.), Env::new(false, 2.));
        seed_task(&mut rt, &jobs, "t1");
        for (state, summary, expected) in [
            ("accepted", r#""Done here""#, "Notes: In progress"),
            ("done", r#""Done here""#, "Outcome: Done here"),
            ("done", "null", "Outcome: No outcome summary."),
        ] {
            let raw = format!(
                r#"{{"task":{{"id":"t1","teamId":"team","ownerAgentId":null,"title":"Ship","doneWhen":[],"state":"{state}","threadId":"th","notes":"In progress","outcomeSummary":{summary},"reasons":[]}},"ancestors":[],"children":[],"openBelow":{{"input":0,"review":0}}}}"#
            );
            rt.update(|s, _| {
                s.navigation.work.detail =
                    Some(TaskDetail::parse(&json(&raw).unwrap(), "t1").unwrap())
            });
            rt.frame(1. / 60.);
            assert!(
                rt.elements()
                    .iter()
                    .any(|e| !e.exiting && e.text.as_deref() == Some(expected)),
                "{expected}"
            );
        }
        click(&mut rt, "work-open-conversation");
        assert!(rt.state.reader.is_thread("th"));
        assert!(rt.state.navigation.is_home());
        rt.update(|s, _| s.thread_denied(true));
        rt.frame(1.);
        click(&mut rt, "thread-back-task");
        assert_eq!(rt.state.navigation.work.selected.as_deref(), Some("t1"));
    }

    #[test]
    fn conversation_return_keeps_drafts_and_survives_reconnect_but_not_another_account() {
        let (mut state, jobs) = super::super::tests::state();
        let profile = std::env::temp_dir().join(crate::draft::new_key().unwrap());
        std::fs::create_dir(&profile).unwrap();
        state.profile = profile.clone();
        let scope = state.status.as_ref().unwrap().scope("th");
        let mut rt = Runtime::new(state, crate::view, (920., 880.), Env::new(false, 2.));
        for user in ["u", "other"] {
            rt.update(|s, _| s.status.as_mut().unwrap().user = "u".into());
            seed_task(&mut rt, &jobs, "t1");
            rt.update(|s, _| {
                s.navigation.work.return_task = Some("t1".into());
                s.navigation.work.order.loaded_query = "ship".into();
                s.navigation.work.edit = TextEdit::new("Half a note");
            });
            rt.frame(1.);
            click(&mut rt, "work-open-conversation");
            assert_eq!(focused(&rt).as_deref(), Some("thread-back-task"));
            let Command::Read(_, query, reply) = jobs.try_recv().unwrap() else {
                panic!()
            };
            assert!(matches!(
                query,
                crate::reader::Query::Window(id, crate::reader::Window::Latest) if id == "th"
            ));
            let page = json(r#"{"thread":{"id":"th","computedTitle":"Thread"},"rows":[]}"#);
            let page = crate::reader::Page::parse(page.unwrap(), "th").unwrap();
            reply.send(Ok(crate::reader::Output::Page(page))).unwrap();
            rt.update(|s, tx| {
                s.poll_reader(tx);
            });
            rt.frame(1.);
            rt.update(|_, tx| tx.focus("message-draft", false));
            rt.frame(1. / 60.);
            if user == "u" {
                rt.paste("Half a message");
                rt.frame(1. / 60.);
            }
            rt.update(|s, _| {
                s.suspend_reader();
                let session = s.status.as_mut().unwrap();
                session.link.boot = "boot-2".into();
                session.user = user.into();
            });
            rt.frame(1.);
            if user == "other" {
                assert!(!has(&rt, "thread-back-task"));
                rt.update(|s, tx| {
                    s.poll_reader(tx);
                });
                assert!(rt.state.reader.return_work.is_none());
                continue;
            }
            click(&mut rt, "thread-back-task");
            let work = &rt.state.navigation.work;
            assert_eq!(work.selected.as_deref(), Some("t1"));
            assert_eq!(work.return_task.as_deref(), Some("t1"));
            assert_eq!(work.query.text, "ship");
            assert_eq!(work.edit.text, "Half a note");
            let message = scope.load(&profile).unwrap().unwrap();
            assert_eq!(message.text, "Half a message");
            assert_eq!(focused(&rt).as_deref(), Some("work-list"));
            while jobs.try_recv().is_ok() {}
        }
        std::fs::remove_dir_all(profile).unwrap();
    }

    #[test]
    fn nested_task_return_restores_inbox_source_and_clears_stale_reload_on_search() {
        let (state, jobs) = super::super::tests::state();
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        let inbox_payload = r#"{"ok":true,"data":{"user":{"id":"u"},"inbox":[{"id":"n1","reason":"mention","readAt":null,"createdAt":"2026-01-01T00:00:00Z","change":{"object":"task","objectId":"t1","kind":"updated"}}],"follows":[]}}"#;

        // 1. Inbox > task > question > Back to task > Escape returns to Inbox and focuses source-n1.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.update(|s, tx| {
            s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
            s.open_inbox(tx);
        });
        let Command::Screen(session, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        let server = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                assert!(
                    super::super::tests::read_http(&mut stream)
                        .starts_with("POST /api/actions/open_user ")
                );
                super::super::tests::write_http(&mut stream, "200 OK", inbox_payload);
                let mut socket = listener.accept().unwrap().0;
                assert!(
                    super::super::tests::read_http(&mut socket)
                        .starts_with("POST /api/actions/search_tasks ")
                );
                super::super::tests::write_http(&mut socket, "200 OK", r#"{"ok":true,"data":[]}"#);
            }
        });
        job(&client(), &session, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        click(&mut rt, "source-n1");
        let _ = jobs.try_recv().unwrap();
        rt.update(|s, tx| {
            s.navigation.work.pending = None;
            s.navigation.work.detail = Some(td("t1", "null"));
            s.open_card(("th".into(), "q1".into()), tx);
        });
        while jobs.try_recv().is_ok() {}
        rt.frame(1.);
        click(&mut rt, "you-return-work");
        let _ = jobs.try_recv().unwrap();
        assert!(jobs.try_recv().is_err());
        assert_eq!(
            rt.state.navigation.inbox_return.as_deref(),
            Some("source-n1")
        );
        assert!(!rt.state.navigation.work.reload_return_list);
        rt.key(rune::KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Inbox);
        let Command::Screen(session, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client(), &session, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert_eq!(focused(&rt).as_deref(), Some("source-n1"));
        server.join().unwrap();

        // 2. Searching in Work after Inbox Back-to-task clears inbox_return and does not leave a stale reload flag.
        rt.update(|s, tx| {
            s.open_source_work("t1".into(), tx);
            s.navigation.inbox_return = Some("source-n1".into());
            s.navigation.work.pending = None;
            s.navigation.work.detail = Some(td("t1", "null"));
            s.open_card(("th".into(), "q1".into()), tx);
        });
        while jobs.try_recv().is_ok() {}
        rt.frame(1.);
        click(&mut rt, "you-return-work");
        while jobs.try_recv().is_ok() {}
        rt.update(|s, tx| s.submit_work_search(tx));
        while jobs.try_recv().is_ok() {}
        assert!(rt.state.navigation.inbox_return.is_none());
        assert!(!rt.state.navigation.work.reload_return_list);
        rt.update(|s, tx| {
            s.navigation.work.pending = None;
            s.navigation.work.rows = vec![td("t2", "null").task];
            s.open_work_task("t2".into(), true, tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.detail = Some(td("t2", "null"));
        });
        rt.frame(1. / 60.);
        rt.key(rune::KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Work);
        assert!(rt.state.navigation.work.selected.is_none());
        assert!(
            jobs.try_recv().is_err(),
            "loaded search results must not reload"
        );
        assert_eq!(focused(&rt).as_deref(), Some("work-task-t2"));
    }

    #[test]
    fn nested_task_return_restores_ordinary_work_query_team_order_and_focus() {
        let (state, jobs) = super::super::tests::state();
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.update(|s, tx| {
            s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
            s.open_work(tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.query = TextEdit::new("ship");
            s.navigation.work.order.loaded_query = "ship".into();
            s.navigation.work.order.custom = true;
            s.navigation.work.team = Some("team-1".into());
            s.navigation.work.rows = vec![td("t1", "null").task];
            s.open_work_task("t1".into(), true, tx);
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.detail = Some(td("t1", "null"));
            s.open_card(("th".into(), "q1".into()), tx);
        });
        while jobs.try_recv().is_ok() {}
        rt.frame(1.);
        // Survives All requests -> another request -> Back to task.
        click(&mut rt, "you-back");
        while jobs.try_recv().is_ok() {}
        rt.update(|s, tx| s.open_card(("th".into(), "q2".into()), tx));
        while jobs.try_recv().is_ok() {}
        rt.frame(1.);
        click(&mut rt, "you-return-work");
        let _ = jobs.try_recv().unwrap();
        assert!(jobs.try_recv().is_err());
        assert_eq!(rt.state.navigation.work.query.text, "ship");
        assert_eq!(rt.state.navigation.work.team.as_deref(), Some("team-1"));
        assert!(rt.state.navigation.work.order.custom);
        assert_eq!(rt.state.navigation.work.return_task.as_deref(), Some("t1"));

        // Unsubmitted edits in work-query must not hijack Escape reloading the loaded query.
        rt.update(|s, _| s.navigation.work.query = TextEdit::new("draft"));
        rt.key(rune::KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Work);
        assert!(rt.state.navigation.work.selected.is_none());
        let Command::Screen(session, job) = jobs
            .try_recv()
            .expect("Escape must reload ordinary work results")
        else {
            panic!()
        };
        let server = thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            assert!(
                super::super::tests::read_http(&mut s1).starts_with("POST /api/actions/open_user ")
            );
            super::super::tests::write_http(
                &mut s1,
                "200 OK",
                r#"{"ok":true,"data":{"user":{"id":"u","teams":[{"id":"team-1","name":"Harbor"}]}}}"#,
            );
            let (mut s2, _) = listener.accept().unwrap();
            let req = super::super::tests::read_http(&mut s2);
            assert!(
                req.starts_with("POST /api/actions/search_tasks ")
                    && req.contains(r#""text":"ship""#)
                    && req.contains(r#""teamId":"team-1""#)
                    && !req.contains("draft"),
                "unexpected search_tasks request: {req}"
            );
            super::super::tests::write_http(
                &mut s2,
                "200 OK",
                r#"{"ok":true,"data":[{"id":"t1","teamId":"team-1","ownerAgentId":null,"title":"Ship","doneWhen":[],"state":"review","threadId":"th","reasons":[]}]}"#,
            );
        });
        job(&client(), &session, &|| true);
        rt.update(|s, tx| assert!(s.poll_work(tx)));
        rt.frame(1. / 60.);
        assert!(has(&rt, "work-task-t1"));
        assert!(!rt.state.navigation.work.reload_return_list);
        assert_eq!(rt.state.navigation.work.team.as_deref(), Some("team-1"));
        assert!(rt.state.navigation.work.order.custom);
        assert_eq!(focused(&rt).as_deref(), Some("work-task-t1"));
        server.join().unwrap();
    }

    #[test]
    fn nested_task_return_preserves_find_and_blocks_identity_change_on_escape_or_back() {
        let (state, jobs) = super::super::tests::state();
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        rt.update(|s, tx| {
            s.status.as_mut().unwrap().link.endpoint = crate::local::Endpoint::Local(port);
            s.show_find(tx);
        });
        while jobs.try_recv().is_ok() {}
        rt.frame(1. / 60.);
        for ch in "ship".chars() {
            rt.key(rune::KeyEvent {
                key: Key::Text(ch.to_string()),
                mods: Mods::default(),
            });
        }
        rt.frame(1. / 60.);
        rt.update(|s, tx| {
            assert!(s.open_find_work("t1".into(), "work-t1-".into(), tx));
            s.find.active = false;
            s.find.purge();
            let _ = jobs.try_recv();
            s.navigation.work.pending = None;
            s.navigation.work.detail = Some(td("t1", "null"));
            s.open_card(("th".into(), "q1".into()), tx);
        });
        while jobs.try_recv().is_ok() {}
        assert!(!rt.state.find.can_go_back());
        rt.frame(1.);
        click(&mut rt, "you-return-work");
        let _ = jobs.try_recv().unwrap();
        assert!(jobs.try_recv().is_err());
        assert!(rt.state.find.can_go_back());
        assert!(!rt.state.navigation.work.reload_return_list);
        rt.key(rune::KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(rt.state.find.active);
        let Command::Read(session, crate::reader::Query::Find(query), reply) =
            jobs.try_recv().expect("Escape must return to Find")
        else {
            panic!()
        };
        assert_eq!(query, "ship");
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            assert!(
                super::super::tests::read_http(&mut stream).starts_with("GET /api/search?q=ship ")
            );
            super::super::tests::write_http(
                &mut stream,
                "200 OK",
                r#"{"conversations":[],"work":[{"id":"t1","title":"Ship","snippet":"hit"}],"documents":[],"apps":[]}"#,
            );
        });
        let hits = crate::find::load(&client(), &session.link, &query).unwrap();
        reply.send(Ok(crate::reader::Output::Found(hits))).unwrap();
        rt.update(|s, tx| assert!(s.poll_reader(tx)));
        rt.frame(1. / 60.);
        assert_eq!(focused(&rt).as_deref(), Some("find-hit-work-t1-"));
        server.join().unwrap();

        // Identity change after Back-to-task blocks Escape and Back from returning to Find or dispatching.
        for use_back_button in [false, true] {
            rt.update(|s, tx| {
                s.status.as_mut().unwrap().user = "u".into();
                assert!(s.open_find_work("t1".into(), "work-t1-".into(), tx));
                s.find.active = false;
                s.find.purge();
                let _ = jobs.try_recv();
                s.navigation.work.pending = None;
                s.navigation.work.detail = Some(td("t1", "null"));
                s.open_card(("th".into(), "q1".into()), tx);
            });
            while jobs.try_recv().is_ok() {}
            rt.frame(1.);
            click(&mut rt, "you-return-work");
            while jobs.try_recv().is_ok() {}
            rt.update(|s, _| s.status.as_mut().unwrap().user = "other".into());
            if use_back_button {
                rt.update(|s, tx| s.close_screen(tx));
            } else {
                rt.key(rune::KeyEvent {
                    key: Key::Escape,
                    mods: Mods::default(),
                });
            }
            rt.frame(1. / 60.);
            assert_eq!(rt.state.navigation.destination, Destination::Home);
            assert!(!rt.state.find.active && !rt.state.find.can_go_back());
            assert!(jobs.try_recv().is_err());
        }
    }

    #[test]
    fn back_to_task_reloads_once_survives_reconnect_and_blocks_identity_or_access_loss() {
        let ln = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = ln.local_addr().unwrap().port();
        let srv = thread::spawn(move || {
            let (mut s, _) = ln.accept().unwrap();
            let req = super::super::tests::read_http(&mut s);
            assert!(
                req.starts_with("POST /api/actions/open_task ")
                    && req.contains(r#""id":"t1""#)
                    && req.to_lowercase().contains("x-api-key: fresh-key")
            );
            super::super::tests::write_http(
                &mut s,
                "403 Forbidden",
                r#"{"ok":false,"problems":[{"code":"no_person"}]}"#,
            );
        });
        let (state, jobs) = super::super::tests::state();
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, _| s.open_you());
        let _ = jobs.try_recv();
        rt.frame(1. / 60.);
        assert!(!has(&rt, "you-return-work"));

        seed_task(&mut rt, &jobs, "t1");
        rt.update(|s, tx| {
            s.open_card(("th".into(), "q1".into()), tx);
            let _ = jobs.try_recv();
            let sess = s.status.as_mut().unwrap();
            (sess.link.boot, sess.link.endpoint, sess.link.key) = (
                "boot-2".into(),
                crate::local::Endpoint::Local(port),
                "fresh-key".into(),
            );
        });
        rt.frame(1.);
        let (x, y) = rt.find("you-return-work").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
        assert!(!rt.state.you.open && rt.state.navigation.destination == Destination::Work);
        let Command::Screen(sess, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        assert!(jobs.try_recv().is_err());
        job(&client(), &sess, &|| true);
        rt.update(|s, tx| assert!(s.poll_work(tx)));
        assert!(
            rt.state.navigation.work.detail.is_none()
                && rt.state.navigation.work.notice == Some(ACCESS_DENIED)
        );
        srv.join().unwrap();

        seed_task(&mut rt, &jobs, "t1");
        rt.update(|s, tx| {
            s.open_card(("th".into(), "q1".into()), tx);
            let _ = jobs.try_recv();
            s.status.as_mut().unwrap().user = "other".into();
        });
        rt.frame(1. / 60.);
        assert!(!has(&rt, "you-return-work"));
    }
}
