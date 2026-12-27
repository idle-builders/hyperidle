use super::*;
use crate::{
    local::Endpoint,
    sidebar_lists::{
        Clock, Doc, Item, Mark, conversation_items, knowledge_items, knowledge_tree, note_what,
        work_items,
    },
};
use std::{
    collections::HashMap,
    io::{Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

const MOMENT: &str = "2030-01-07T10:00:00.000Z";
const LIMIT: Duration = Duration::from_secs(5);

fn mark_word(mark: Option<Mark>) -> &'static str {
    match mark {
        Some(Mark::Input) => "input",
        Some(Mark::Review) => "review",
        Some(Mark::Mention) => "mention",
        Some(Mark::Queued) => "queued",
        Some(Mark::Run) => "run",
        Some(Mark::Done) => "done",
        Some(Mark::Stopped) => "stopped",
        None => "",
    }
}

fn format_item(spine: &str, i: &Item) -> String {
    format!(
        "{spine}|{}|{}|{}|mark={}|{}|{}|yours={}|fresh={}|team={}|arch={}|pin={}|canArch={}|pos={}|at={}",
        i.id,
        i.title,
        i.state,
        mark_word(i.mark),
        i.who,
        i.age,
        i.yours,
        i.fresh,
        i.team.as_deref().unwrap_or(""),
        i.archived,
        i.pinned,
        i.can_archive,
        i.position,
        i.at,
    )
}

fn format_tree(nodes: &[Doc], depth: usize, out: &mut Vec<String>) {
    for n in nodes {
        out.push(format!(
            "tree|{}{}|{}|{}|team={}|icon={}|note={}",
            "  ".repeat(depth),
            if n.space { "S" } else { "D" },
            n.id,
            n.title,
            n.team,
            n.icon.as_deref().unwrap_or(""),
            n.note.unwrap_or(""),
        ));
        format_tree(&n.children, depth + 1, out);
    }
}

/// A real local HTTP server answering the five sidebar actions from a fixed map.
pub(crate) fn answering(replies: HashMap<&'static str, String>) -> Connection {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for socket in listener.incoming() {
            let mut socket = socket.unwrap();
            socket.set_read_timeout(Some(LIMIT)).unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                socket.read_exact(&mut b).unwrap();
                head.push(b[0]);
            }
            let head = String::from_utf8(head).unwrap();
            let size: usize =
                crate::transport::header(&head, "content-length").map_or(0, |n| n.parse().unwrap());
            socket.read_exact(&mut vec![0; size]).unwrap();
            let action = head
                .split_whitespace()
                .nth(1)
                .and_then(|p| p.strip_prefix("/api/actions/"))
                .unwrap_or("");
            let body = replies
                .get(action)
                .map_or(r#"{"ok":true,"data":[]}"#, String::as_str);
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });
    Connection {
        workspace: "w".into(),
        boot: "b".into(),
        endpoint: Endpoint::Local(port),
        key: "k".into(),
    }
}

fn replies(
    me: &str,
    users: &str,
    threads: &str,
    tasks: &str,
    docs: &str,
) -> HashMap<&'static str, String> {
    HashMap::from([
        ("open_user", format!(r#"{{"ok":true,"data":{me}}}"#)),
        ("search_users", format!(r#"{{"ok":true,"data":{users}}}"#)),
        (
            "search_threads",
            format!(r#"{{"ok":true,"data":{threads}}}"#),
        ),
        ("search_tasks", format!(r#"{{"ok":true,"data":{tasks}}}"#)),
        (
            "search_documents",
            format!(r#"{{"ok":true,"data":{docs}}}"#),
        ),
    ])
}

#[test]
fn parsed_rows_handle_every_field_null_missing_and_unknown_states() {
    let me = r#"{
        "user": {"id": "u-me"},
        "inbox": [
            {"id": "n-null-change", "readAt": null, "change": null},
            {
                "id": "n-mention",
                "readAt": null,
                "change": {
                    "object": "thread", "objectId": "th-1", "kind": "message",
                    "actor": "u-maya", "at": "2030-01-07T09:50:00.000Z",
                    "after": {"type": "plain", "payload": {"refs": [{"kind": "mention", "identityId": "u-me"}]}}
                }
            },
            {
                "id": "n-read-done",
                "readAt": "2030-01-07T09:55:00.000Z",
                "change": {
                    "object": "task", "objectId": "tk-1", "kind": "changed",
                    "actor": "u-bot", "at": "2030-01-07T09:40:00.000Z",
                    "after": {"state": "done"}
                }
            },
            {
                "id": "n-published",
                "change": {
                    "object": "document", "objectId": "d-1", "kind": "changed",
                    "actor": "u-maya", "at": "2030-01-07T09:30:00.000Z",
                    "after": {"status": "active"}
                }
            },
            {
                "id": "n-review",
                "readAt": "2030-01-07T09:59:00.000Z",
                "change": {
                    "object": "thread", "objectId": "th-2", "kind": "message",
                    "actor": "u-bot", "at": "2030-01-07T09:20:00.000Z",
                    "after": {"type": "review"}
                }
            }
        ]
    }"#;
    let users = r#"[
        {"id": "u-me", "name": "Finn Olsen", "teams": [{"id": "t-prod", "name": "Product"}]},
        {"id": "u-maya", "name": "Maya Lin", "run": false, "teams": [{"id": "t-sup", "name": "Support"}]},
        {"id": "u-bot", "name": "Claude for Finn", "run": true, "teams": [{"id": "t-run-only", "name": "Hidden Run Team"}]}
    ]"#;
    let threads = r#"[
        {
            "id": "th-1", "computedTitle": "Pinned mention", "lastActiveAt": "2030-01-07T09:50:00.000Z",
            "lastSenderId": "u-maya", "lastMessagePreview": "hi @Finn",
            "mentionsYou": true, "need": null, "pinned": true, "position": 7, "resolvedAt": null
        },
        {
            "id": "th-2", "computedTitle": "Archived resolved", "lastActiveAt": "2030-01-07T09:00:00.000Z",
            "lastSenderId": null, "lastMessagePreview": null,
            "mentionsYou": false, "need": "unknown_need", "pinned": false, "resolvedAt": "2030-01-07T09:10:00.000Z"
        },
        {
            "id": "th-3", "computedTitle": "Stuck ask", "lastActiveAt": "2030-01-07T08:00:00.000Z",
            "need": "stuck"
        }
    ]"#;
    let tasks = r#"[
        {
            "id": "tk-1", "parentTaskId": null, "teamId": "t-prod", "ownerAgentId": "u-bot",
            "title": "Paused hold", "state": "in_progress", "need": "input", "paused": "hold",
            "updatedAt": "2030-01-07T09:00:00.000Z", "archivedAt": null, "position": 3
        },
        {
            "id": "tk-2", "parentTaskId": null, "teamId": "t-prod", "ownerAgentId": null,
            "title": "Archived done", "state": "done", "need": null, "paused": "stopped",
            "updatedAt": "2030-01-07T08:00:00.000Z", "archivedAt": "2030-01-07T08:30:00.000Z"
        },
        {
            "id": "tk-bad", "parentTaskId": null, "teamId": "t-prod", "ownerAgentId": null,
            "title": "Unknown state", "state": "invented", "updatedAt": "2030-01-07T08:00:00.000Z"
        }
    ]"#;
    let docs = r#"[
        {
            "id": "d-root", "title": "Root doc", "status": "active", "format": "markdown",
            "updatedBy": "u-maya", "updatedAt": "2030-01-07T09:00:00.000Z",
            "scopeId": "t-prod", "parentKind": null, "parentId": null, "position": 2, "icon": "📦"
        },
        {
            "id": "d-child", "title": "Child app draft", "status": "proposed", "format": "html",
            "updatedBy": "u-maya", "updatedAt": "2030-01-07T09:10:00.000Z",
            "scopeId": "t-prod", "parentKind": "document", "parentId": "d-root", "position": 1, "icon": null
        }
    ]"#;
    let link = answering(replies(me, users, threads, tasks, docs));
    let (send, woken) = mpsc::channel();
    let mut data = SidebarData::new(
        &Session {
            link,
            user: "u-me".into(),
        },
        Arc::new(move || {
            let _ = send.send(());
        }),
    );
    assert_eq!(data.you(), "u-me");
    for _ in 0..5 {
        woken.recv_timeout(LIMIT).expect("answer");
    }
    assert!(data.poll());

    assert_eq!(data.you(), "u-me");
    let names = data.names();
    assert_eq!(names.get("u-me").map(String::as_str), Some("Finn"));
    assert_eq!(
        names.get("u-bot").map(String::as_str),
        Some("Claude for Finn")
    );
    // Run-only teams are excluded.
    let teams = data.teams();
    assert_eq!(
        teams.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
        ["Product", "Support"]
    );

    // Unknown `need` is ignored in both `threads()` and `waiting()`.
    let threads = data.threads().unwrap();
    assert_eq!(threads.len(), 3);
    assert!(
        threads[0].mentions_you
            && threads[0].pinned
            && threads[0].position == 7
            && !threads[0].resolved
    );
    assert!(
        !threads[1].mentions_you
            && threads[1].need.is_none()
            && threads[1].position == 0
            && threads[1].resolved
    );
    assert_eq!(threads[2].need, Some(Need::Stuck));
    assert_eq!(data.waiting(), 1);

    // Unknown task state is dropped; paused, archived, position are parsed.
    let tasks = data.tasks().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0].paused, Some(Paused::Hold));
    assert_eq!(tasks[0].need, Some(Need::Input));
    assert!(!tasks[0].archived && tasks[0].position == 3);
    assert_eq!(tasks[1].paused, Some(Paused::Stopped));
    assert!(tasks[1].archived && tasks[1].position == 0);

    // Tree nesting, icon, html + proposed note are parsed.
    let tree = knowledge_tree(&data.docs().unwrap(), &teams);
    let mut lines = Vec::new();
    format_tree(&tree, 0, &mut lines);
    assert_eq!(
        lines,
        [
            "tree|S|t-prod|Product|team=t-prod|icon=|note=",
            "tree|  D|d-root|Root doc|team=t-prod|icon=📦|note=",
            "tree|    D|d-child|Child app draft|team=t-prod|icon=|note=app · draft",
            "tree|S|t-sup|Support|team=t-sup|icon=|note=",
        ]
    );

    // Null change dropped; readAt null/missing unread; after.state/status/type/refs parsed.
    let inbox = data.inbox();
    assert_eq!(data.unread(), 2);
    let notes: Vec<String> = inbox
        .iter()
        .map(|n| {
            format!(
                "{}|{}|{}",
                n.id,
                n.read,
                note_what(&n.change, &names, "u-me")
            )
        })
        .collect();
    assert_eq!(
        notes,
        [
            "n-mention|false|Mentioned you · Maya",
            "n-read-done|true|Task done · Claude for Finn",
            "n-published|false|Published · Maya",
            "n-review|true|Claude for Finn raised a review",
        ]
    );
}

/// What the old `sidebar-lists.ts` made of the demo company's five answers, at `MOMENT` in UTC.
const FINN_ITEMS: &[&str] = &[
    "conversations|thr-demo-task-trials-layout|Comparison table, stacked layout|Needs review|mark=review|Designer|5h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T04:53:00.000Z",
    "conversations|thr-demo-task-trials-card|Decide when the card is taken|Stuck|mark=input|Builder asks|6h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T03:28:00.000Z",
    "conversations|demo-thread-trial-end|Trial-end confusion, three tickets|Needs review|mark=review|Builder|8h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T02:00:00.000Z",
    "conversations|demo-thread-rollout-rule|Rollout rule, written down|Needs input|mark=input|Maya asks|11h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=2030-01-06T23:00:00.000Z",
    "conversations|thr-demo-task-refund-wording|Refund wording|Maya:|mark=|@Finn Olsen can you read the second paragraph before I approve it? It is the one customers quote back to us.|3m|yours=false|fresh=false|team=|arch=false|pin=false|canArch=true|pos=0|at=2030-01-07T09:57:00.000Z",
    "conversations|demo-thread-ten-days|Should trials be 10 days?|Growth:|mark=|About 1 in 5. This line should say so.|5h|yours=false|fresh=false|team=|arch=false|pin=false|canArch=true|pos=0|at=2030-01-07T04:27:00.000Z",
    "conversations|demo-thread-pricing-q4|Pricing page, Q4 pass|Growth:|mark=|App: Pricing page, two options|23h|yours=false|fresh=false|team=|arch=false|pin=false|canArch=true|pos=0|at=2030-01-06T10:24:00.000Z",
    "conversations|demo-thread-onboarding-emails|Onboarding emails|Growth:|mark=|How we onboard a new customer|Thu|yours=false|fresh=false|team=|arch=false|pin=false|canArch=true|pos=0|at=2030-01-03T08:03:00.000Z",
    "conversations|demo-thread-support-hire|Support hire, second round|Maya:|mark=|Second round is done. Two candidates left; notes are in the shared drive.|31 Dec|yours=false|fresh=false|team=|arch=false|pin=false|canArch=true|pos=0|at=2029-12-31T06:53:00.000Z",
    "work|demo-task-proration|Proration math covered end to end|Done|mark=done|Builder|12h|yours=false|fresh=true|team=demo-team-product|arch=false|pin=false|canArch=true|pos=0|at=2030-01-06T21:23:00.000Z",
    "work|demo-task-explain-trial-end|Explain what happens when a trial ends|Needs review|mark=review|Builder|8h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T02:00:00.000Z",
    "work|demo-task-refund-wording|Refund wording|Needs review|mark=review|Designer|2h|yours=false|fresh=false|team=demo-team-support|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T08:00:00.000Z",
    "work|demo-task-weekly-themes|Support themes, weekly|12 of 13 done|mark=run|Growth|Thu|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-03T01:03:00.000Z",
    "work|demo-task-trials|Trials that convert without a call|6 of 12 done|mark=run|Growth|1h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T08:15:00.000Z",
    "work|demo-task-metering|Usage-based tier, metering|Under way|mark=run|Builder|2h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T08:00:00.000Z",
    "work|demo-task-utc|Trial dates normalised to UTC|Done|mark=done|Builder|10h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=true|pos=0|at=2030-01-06T23:38:00.000Z",
    "work|demo-task-run-job|Look up the payment gateway options|Done|mark=done|Claude for Finn|1h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=true|pos=0|at=2030-01-07T08:31:00.000Z",
    "knowledge|demo-doc-deploy-rule|Deploy rule|Publish?|mark=review|draft by Facilitation|4h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=",
    "knowledge|demo-doc-refund-wording|Refund wording|Publish?|mark=review|draft by Designer|2h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=",
    "knowledge|demo-doc-how-we-price|How we price|Edited by Growth|mark=|Product|Sat|yours=false|fresh=true|team=|arch=false|pin=false|canArch=false|pos=0|at=",
];

const FINN_NOTES: &[&str] = &[
    "demo-founder:demo-ch-thread-layout-review|read=true|Designer raised a review",
    "demo-founder:demo-ch-task-proration|read=false|Task done · Builder",
    "demo-founder:demo-ch-doc-how-we-price|read=false|Edited by Growth",
    "demo-founder:demo-ch-doc-july-themes|read=true|Published · Maya",
];

const MAYA_ITEMS: &[&str] = &[
    "conversations|thr-demo-task-refund-wording|Refund wording|Needs review|mark=review|You|3m|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T09:57:00.000Z",
    "conversations|demo-thread-trial-end|Trial-end confusion, three tickets|Needs review|mark=review|Builder|8h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T02:00:00.000Z",
    "conversations|demo-thread-rollout-rule|Rollout rule, written down|You:|mark=|Rollout rule, written down: will you own it?|11h|yours=false|fresh=false|team=|arch=false|pin=false|canArch=true|pos=0|at=2030-01-06T23:00:00.000Z",
    "conversations|demo-thread-support-hire|Support hire, second round|You:|mark=|Second round is done. Two candidates left; notes are in the shared drive.|31 Dec|yours=false|fresh=false|team=|arch=false|pin=false|canArch=true|pos=0|at=2029-12-31T06:53:00.000Z",
    "work|demo-task-explain-trial-end|Explain what happens when a trial ends|Needs review|mark=review|Builder|8h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T02:00:00.000Z",
    "work|demo-task-refund-wording|Refund wording|Needs review|mark=review|Designer|2h|yours=false|fresh=false|team=demo-team-support|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T08:00:00.000Z",
    "work|demo-task-weekly-themes|Support themes, weekly|12 of 13 done|mark=run|Growth|Thu|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-03T01:03:00.000Z",
    "work|demo-task-trials|Trials that convert without a call|6 of 12 done|mark=run|Growth|1h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T08:15:00.000Z",
    "work|demo-task-metering|Usage-based tier, metering|Under way|mark=run|Builder|2h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=false|pos=0|at=2030-01-07T08:00:00.000Z",
    "work|demo-task-proration|Proration math covered end to end|Done|mark=done|Builder|12h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=true|pos=0|at=2030-01-06T21:23:00.000Z",
    "work|demo-task-utc|Trial dates normalised to UTC|Done|mark=done|Builder|10h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=true|pos=0|at=2030-01-06T23:38:00.000Z",
    "work|demo-task-run-job|Look up the payment gateway options|Done|mark=done|Claude for Finn|1h|yours=false|fresh=false|team=demo-team-product|arch=false|pin=false|canArch=true|pos=0|at=2030-01-07T08:31:00.000Z",
    "knowledge|demo-doc-ten-days|Should trials be 10 days?|Publish?|mark=review|draft by Finn|yesterday|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=",
    "knowledge|demo-doc-deploy-rule|Deploy rule|Publish?|mark=review|draft by Facilitation|4h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=",
    "knowledge|demo-doc-refund-wording|Refund wording|Publish?|mark=review|draft by Designer|2h|yours=true|fresh=false|team=|arch=false|pin=false|canArch=false|pos=0|at=",
];

const DEMO_TREE: &[&str] = &[
    "tree|S|demo-team-olsen-labs|Olsen Labs|team=demo-team-olsen-labs|icon=|note=",
    "tree|S|demo-team-product|Product|team=demo-team-product|icon=|note=",
    "tree|  D|demo-doc-how-we-price|How we price|team=demo-team-product|icon=💷|note=",
    "tree|    D|demo-doc-trials|Trials|team=demo-team-product|icon=⏳|note=",
    "tree|    D|demo-doc-tiers|Tiers and metering|team=demo-team-product|icon=📊|note=",
    "tree|    D|demo-doc-ten-days|Should trials be 10 days?|team=demo-team-product|icon=🤔|note=draft",
    "tree|    D|demo-doc-app-which-plan|Which plan fits|team=demo-team-product|icon=|note=app",
    "tree|  D|demo-doc-clean-feature|What a clean feature looks like|team=demo-team-product|icon=|note=",
    "tree|  D|demo-doc-engineering|Engineering|team=demo-team-product|icon=🛠️|note=",
    "tree|    D|demo-doc-deploy-rule|Deploy rule|team=demo-team-product|icon=|note=draft",
    "tree|    D|demo-doc-tracing|Tracing the codebase|team=demo-team-product|icon=|note=",
    "tree|S|demo-team-support|Support|team=demo-team-support|icon=|note=",
    "tree|  D|demo-doc-july-themes|July support themes|team=demo-team-support|icon=|note=",
    "tree|  D|demo-doc-refund-wording|Refund wording|team=demo-team-support|icon=|note=draft",
];

/// The real server on the demo company, in a throwaway profile. Needs `HYPERIDLE_PG_BIN` and
/// `cargo build -p hyperidle-parity -p hyperidle-host -p hyperidle-server -p hyperidle-runner`.
struct Demo {
    host: Child,
    profile: tempfile::TempDir,
}

impl Demo {
    fn start() -> Self {
        let exe = std::env::current_exe().unwrap();
        let bin: PathBuf = exe
            .ancestors()
            .find(|dir| dir.join("hyperidle-host").is_file())
            .expect("built server programs")
            .into();
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let profile = tempfile::Builder::new()
            .prefix("hil.")
            .tempdir_in("/tmp")
            .unwrap();
        let made = Command::new(bin.join("hyperidle-parity"))
            .arg(profile.path())
            .arg(MOMENT)
            .status()
            .unwrap();
        assert!(made.success());
        let host = Command::new(bin.join("hyperidle-host"))
            .arg(profile.path())
            .env("HYPERIDLE_RESOURCES", repo)
            .env("HYPERIDLE_BIN_DIR", bin)
            .spawn()
            .unwrap();
        Self { host, profile }
    }

    fn session(&self) -> Session {
        let until = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(link) = crate::local::connection(self.profile.path())
                && let Ok(user) = crate::api::request(&crate::transport::client(), &link, None)
            {
                return Session { link, user };
            }
            assert!(Instant::now() < until, "the workspace did not start");
            thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Demo {
    fn drop(&mut self) {
        let _ = Command::new("kill")
            .arg(self.host.id().to_string())
            .status();
        let _ = self.host.wait();
    }
}

fn check_demo_person(
    session: &Session,
    expected_you: &str,
    expected_unread: usize,
    expected_waiting: usize,
    expected_items: &[&str],
    expected_notes: &[&str],
) {
    let (send, woken) = mpsc::channel();
    let mut data = SidebarData::new(
        session,
        Arc::new(move || {
            let _ = send.send(());
        }),
    );
    let answers = |data: &mut SidebarData, count| {
        for _ in 0..count {
            woken.recv_timeout(Duration::from_secs(30)).expect("a read");
        }
        assert!(data.poll());
    };
    answers(&mut data, 5);
    let person = format!("user:{}", session.user);
    let topics = ["conversations", "documents", "tasks", "users", &person];
    assert_eq!(data.topics(), topics.map(String::from).into());
    data.changed(&person);
    answers(&mut data, 1);
    data.reload();
    answers(&mut data, 5);
    let clock = Clock {
        now_ms: crate::reader::parse_iso_ms(MOMENT).unwrap(),
        utc_offset_secs: &|_| 0,
    };
    let (you, names, teams, inbox) = (data.you(), data.names(), data.teams(), data.inbox());
    let conversations = conversation_items(&data.threads().unwrap(), you, &names, &inbox, clock);
    let work = work_items(&data.tasks().unwrap(), &names, &inbox, clock);
    let docs = data.docs().unwrap();
    let knowledge = knowledge_items(&docs, you, &names, &teams, &inbox, clock);
    let tree = knowledge_tree(&docs, &teams);
    assert_eq!(
        (you, data.unread(), data.waiting()),
        (expected_you, expected_unread, expected_waiting)
    );
    let shown: Vec<String> = [
        ("conversations", &conversations),
        ("work", &work),
        ("knowledge", &knowledge),
    ]
    .into_iter()
    .flat_map(|(spine, items)| items.iter().map(move |i| format_item(spine, i)))
    .collect();
    assert_eq!(shown, expected_items);
    let notes: Vec<String> = inbox
        .iter()
        .map(|n| {
            format!(
                "{}|read={}|{}",
                n.id,
                n.read,
                note_what(&n.change, &names, you)
            )
        })
        .collect();
    assert_eq!(notes, expected_notes);
    let mut tree_lines = Vec::new();
    format_tree(&tree, 0, &mut tree_lines);
    assert_eq!(tree_lines, DEMO_TREE);
}

#[test]
#[ignore = "needs PostgreSQL and the built server programs"]
fn the_real_server_fills_the_sidebar_for_finn() {
    let demo = Demo::start();
    let finn = demo.session();
    check_demo_person(&finn, "demo-founder", 2, 4, FINN_ITEMS, FINN_NOTES);

    let maya = Session {
        link: Connection {
            key: "parity-maya-key".into(),
            ..finn.link.clone()
        },
        user: "demo-human-maya".into(),
    };
    check_demo_person(&maya, "demo-human-maya", 0, 2, MAYA_ITEMS, &[]);
}
