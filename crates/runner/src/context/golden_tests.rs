//! What an agent reads, against the old app's own output (tools/parity/record-prompts.sh).
use hyperidle_storage::Store;
use postgres::{Client, NoTls};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::{Arc, Mutex},
};

#[path = "../../tests/support/mod.rs"]
mod support;

const NOW: &str = "2026-01-01T00:00:00.000Z";

fn recorded(name: &str) -> Value {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/recorded/{name}.json"));
    serde_json::from_slice(&fs::read(file).unwrap()).unwrap()
}

/// Every path below `dir`: a folder as "", a file as its mode and body.
fn snapshot(root: &Path, dir: &str, files: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(root.join(dir)).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let path = if dir.is_empty() {
            name
        } else {
            format!("{dir}/{name}")
        };
        let meta = entry.metadata().unwrap();
        if meta.is_dir() {
            files.insert(format!("{path}/"), String::new());
            snapshot(root, &path, files);
        } else {
            let mode = meta.permissions().mode() & 0o777;
            let body = fs::read_to_string(entry.path()).unwrap();
            files.insert(path, format!("{mode:o}\n{body}"));
        }
    }
}

/// Prepares the run `lease` holds and notes every way it differs from what the old app did.
fn check(
    name: &str,
    step: &Value,
    folder: &Path,
    lease: &crate::queue::Lease,
    wrong: &mut Vec<String>,
) {
    let run = &step["runs"][0];
    let session = step["session"].as_str().unwrap();
    let sent = super::prepare(folder, session, "<now>", lease).unwrap();
    let at = format!("{name} {}", step["row"]["id"].as_str().unwrap_or("retry"));
    if sent != run["text"].as_str().unwrap() {
        wrong.push(format!("{at}: sent text\n{}", differ(&run["text"], &sent)));
    }
    let want: BTreeMap<String, String> = run["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| {
            let body = match file["mode"].as_str() {
                Some(mode) => format!("{mode}\n{}", file["body"].as_str().unwrap()),
                None => String::new(),
            };
            (file["path"].as_str().unwrap().to_owned(), body)
        })
        .collect();
    let mut got = BTreeMap::new();
    snapshot(folder, "", &mut got);
    for path in want
        .keys()
        .chain(got.keys().filter(|p| !want.contains_key(*p)))
    {
        match (want.get(path), got.get(path)) {
            (Some(a), Some(b)) if a == b => {}
            (Some(a), Some(b)) => wrong.push(format!("{at}: {path}\n{}", differ(&json!(a), b))),
            (Some(_), None) => wrong.push(format!("{at}: {path} is missing")),
            (None, _) => wrong.push(format!("{at}: {path} is extra")),
        }
    }
}

fn report(wrong: &[String]) {
    assert!(
        wrong.is_empty(),
        "{} differences:\n{}",
        wrong.len(),
        wrong[..wrong.len().min(8)].join("\n")
    );
}

fn put(folder: &Path, files: &Value) {
    for (file, body) in files.as_object().into_iter().flatten() {
        let target = folder.join(file);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, body.as_str().unwrap()).unwrap();
    }
}

const CASES: [&str; 10] = [
    "task",
    "conversation",
    "program-run",
    "empty-task",
    "outside-team",
    "long",
    "replies",
    "retry",
    "handover",
    "odd-text",
];

#[test]
fn an_agent_reads_what_it_read_in_the_old_app() {
    let mut wrong = vec![];
    for name in CASES {
        let temp = hyperidle_domain::temp::TempDir::new().unwrap();
        let case = recorded(name);
        let mut previous: Option<std::path::PathBuf> = None;
        for step in case["steps"].as_array().unwrap() {
            let run = &step["runs"][0];
            let request = &step["request"];
            let folder = temp.path().join(run["folder"].as_str().unwrap());
            if let Some(previous) = &previous {
                put(previous, &step["writes"]);
            }
            let text = |field: &str| request[field].as_str().map(str::to_owned);
            let lease = crate::queue::Lease {
                id: String::new(),
                token: String::new(),
                agent: text("agentId").unwrap(),
                stream: text("streamId").unwrap(),
                task: text("taskId"),
                team: text("teamId"),
                source_kind: text("sourceKind").unwrap(),
                source_id: text("sourceId").unwrap(),
                correlation: text("sourceCorrelationJson").unwrap(),
                payload: request["payload"].clone(),
                attempt: 0,
                server_session: None,
                previous_error: None,
            };
            check(name, step, &folder, &lease, &mut wrong);
            put(&folder, &step["files"]);
            previous = Some(folder);
        }
    }
    report(&wrong);
}

/// The first place two texts part, with a little of each.
fn differ(want: &Value, got: &str) -> String {
    let want = want.as_str().unwrap();
    let same = want
        .char_indices()
        .zip(got.chars())
        .find(|((_, a), b)| a != b)
        .map_or(want.len().min(got.len()), |((i, _), _)| i);
    let from = want.floor_char_boundary(same.saturating_sub(80));
    let part = |s: &str| s[from..].chars().take(240).collect::<String>();
    format!("  old: {:?}\n  new: {:?}", part(want), part(got))
}

#[test]
fn an_agent_sees_the_old_tools() {
    let old = recorded("tools");
    let new: Value = serde_json::from_str(include_str!("../actions.json")).unwrap();
    let by_name = |list: &Value| -> Vec<(String, Value, Value)> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["name"].as_str().unwrap().to_owned(),
                    t["description"].clone(),
                    t["inputSchema"].clone(),
                )
            })
            .collect()
    };
    let (old, new) = (by_name(&old), by_name(&new));
    let names =
        |list: &[(String, Value, Value)]| list.iter().map(|t| t.0.clone()).collect::<Vec<_>>();
    assert_eq!(names(&old), names(&new));
    let mut wrong = vec![];
    for (old, new) in old.iter().zip(&new) {
        if old.1 != new.1 {
            wrong.push(format!(
                "{}: description\n  old: {}\n  new: {}",
                old.0, old.1, new.1
            ));
        }
        if old.2 != new.2 {
            wrong.push(format!(
                "{}: input\n  old: {}\n  new: {}",
                old.0, old.2, new.2
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The same cases from the inbox row on: this runner reads what the old one read from the server,
/// queues its own request and prepares the run from that.
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn an_inbox_row_leads_to_what_it_led_to_in_the_old_app() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // What the server answers for the step at hand: the agent, its unread row and the recorded replies.
    let server = Arc::new(Mutex::new((Value::Null, Value::Null)));
    let addr = {
        let server = server.clone();
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri, body: String| {
            let server = server.clone();
            async move {
                let action = uri.path().rsplit('/').next().unwrap().to_owned();
                let args: Value = serde_json::from_str(&body).unwrap();
                let (agent, step) = &*server.lock().unwrap();
                let calls = step["door"].as_array().unwrap();
                let data = match action.as_str() {
                    "open_user" => json!({"user": agent, "inbox": [step["row"]]}),
                    "edit_user" | "edit_task" => json!({}),
                    _ => calls
                        .iter()
                        .find(|call| call["action"] == action && call["args"] == args)
                        .or_else(|| calls.iter().find(|call| call["action"] == action))
                        .map_or(Value::Null, |call| call["reply"].clone()),
                };
                let reply = if data.is_null() {
                    json!({"ok": false, "problems": [{"code": "not_found"}]})
                } else {
                    json!({"ok": true, "data": data})
                };
                let status = if data.is_null() { 422 } else { 200 };
                (
                    axum::http::StatusCode::from_u16(status).unwrap(),
                    axum::Json(reply),
                )
            }
        });
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            addr
        })
    };

    let mut wrong = vec![];
    for name in CASES {
        let mut databases = support::Databases {
            admin: Client::connect(&url, NoTls).unwrap(),
            names: vec![],
        };
        let local = databases.prepare(&url, &name.replace('-', "_"), Store::Runner, "runner-db");
        let mut db = Client::connect(&local, NoTls).unwrap();
        let temp = hyperidle_domain::temp::TempDir::new().unwrap();
        let case = recorded(name);
        let agent = case["agent"]["id"].as_str().unwrap();
        hyperidle_storage::keys::persist_agent_runner_key(&mut db, agent, "key", NOW).unwrap();
        let mut previous: Option<std::path::PathBuf> = None;
        for (number, step) in case["steps"].as_array().unwrap().iter().enumerate() {
            if let Some(previous) = &previous {
                put(previous, &step["writes"]);
            }
            *server.lock().unwrap() = (case["agent"].clone(), step.clone());
            let at = format!("2026-01-01T00:{number:02}:00.000Z");
            if step["retry"] != true {
                crate::inbox::pickup(&mut db, addr, agent, &at, &mut Default::default()).unwrap();
            }
            let Some(lease) =
                crate::queue::claim(&mut db, "test", at.as_str(), 60_000, &[], &[]).unwrap()
            else {
                wrong.push(format!(
                    "{name} {}: nothing was queued",
                    step["row"]["id"].as_str().unwrap_or("retry")
                ));
                break;
            };
            let req_row = db
                .query_one(
                    "SELECT user_id FROM agent_session_requests WHERE id=$1",
                    &[&lease.id],
                )
                .unwrap();
            let got_user: Option<&str> = req_row.get(0);
            let request = &step["request"];
            for (field, got) in [
                ("sourceKind", Some(lease.source_kind.as_str())),
                ("sourceId", Some(lease.source_id.as_str())),
                ("streamId", Some(lease.stream.as_str())),
                ("taskId", lease.task.as_deref()),
                ("teamId", lease.team.as_deref()),
                ("userId", got_user),
            ] {
                if request[field].as_str() != got {
                    wrong.push(format!(
                        "{name} {}: {field} is {got:?}, was {}",
                        step["row"]["id"], request[field]
                    ));
                }
            }
            if request["sourceCorrelationJson"].as_str()
                != Some(crate::context_text::correlation(&lease.correlation).as_str())
            {
                wrong.push(format!(
                    "{name} {}: correlation is {}, was {}",
                    step["row"]["id"],
                    crate::context_text::correlation(&lease.correlation),
                    request["sourceCorrelationJson"]
                ));
            }
            let run = &step["runs"][0];
            let folder = temp.path().join(run["folder"].as_str().unwrap());
            let session = step["session"].as_str().unwrap();
            check(name, step, &folder, &lease, &mut wrong);
            put(&folder, &step["files"]);
            let next_is_retry = case["steps"]
                .as_array()
                .unwrap()
                .get(number + 1)
                .is_some_and(|next| next["retry"] == true);
            if next_is_retry {
                let sid = crate::sessions::admit(
                    &mut db,
                    &lease,
                    "default",
                    folder.to_str().unwrap(),
                    &at,
                )
                .unwrap()
                .unwrap();
                crate::sessions::settle(
                    &mut db,
                    &lease.id,
                    &sid,
                    crate::sessions::ResultOfTurn::Retry {
                        after: &at,
                        error: "transient crash",
                        remember: true,
                        tokens: None,
                    },
                    None,
                    &at,
                )
                .unwrap();
            } else {
                db.execute("DELETE FROM agent_session_requests", &[])
                    .unwrap();
                let program =
                    (step["noProgramSession"] != true).then(|| format!("program-{number}"));
                db.execute(
                    "INSERT INTO sessions(id,agent_id,task_id,model_tier,started_at,state,source_kind,source_correlation_json,harness_session_id,sandbox_snapshot)
                     VALUES($1,$2,$3,'default',$4,'done',$5,$6,$7,$8)",
                    &[
                        &session,
                        &agent,
                        &lease.task,
                        &at,
                        &lease.source_kind,
                        &lease.correlation,
                        &program,
                        &folder.to_str().unwrap(),
                    ],
                )
                .unwrap();
                if let Some(asked) = step["asks"].as_str() {
                    db.execute(
                        "INSERT INTO review_sessions(id,review_message_id,session_id,created_at) VALUES($1,$2,$3,$4)",
                        &[&format!("ask-{number}"), &asked, &session, &at],
                    )
                    .unwrap();
                }
            }
            previous = Some(folder);
        }
    }
    report(&wrong);
}
