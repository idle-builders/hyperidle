#[path = "support/sockets.rs"]
mod sockets;
mod support;
use serde_json::{Value, json};
use sockets::*;
use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::RwLock;

async fn setup(
    url: &str,
    schema: &str,
) -> (
    Arc<RwLock<tokio_postgres::Client>>,
    SocketAddr,
    tokio::task::JoinHandle<()>,
) {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute(
        "SET search_path=public;
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash,owner_user_id) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex'),NULL),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex'),NULL),
           ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex'),NULL),
           ('owned_bot','OwnedBot','ai','agent','active','2025',encode(sha256('owned-secret'),'hex'),'me'),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL,NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),('other','t'),('agent','t'),('owned_bot','t');",
    )
    .await
    .unwrap();
    let db = Arc::new(RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (db, addr, server)
}

async fn recv_topics(
    ws: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    expected_topics: &[&str],
    kind: &str,
    object: &str,
    object_id: &str,
    forbidden_substring: Option<&str>,
) -> Vec<Value> {
    let mut remaining: HashSet<&str> = expected_topics.iter().copied().collect();
    let mut frames = Vec::with_capacity(expected_topics.len());
    for _ in 0..expected_topics.len() {
        let frame = next_ws(ws).await;
        assert_eq!(frame["type"], "update", "{frame}");
        assert_eq!(frame["kind"], kind, "{frame}");
        assert_eq!(frame["data"]["object"], object, "{frame}");
        assert_eq!(frame["data"]["objectId"], object_id, "{frame}");
        assert!(frame["data"]["id"].is_string(), "{frame}");
        assert!(frame["data"]["actor"].is_string(), "{frame}");
        assert!(frame["data"]["at"].is_string(), "{frame}");
        assert!(frame["data"].get("before").is_none(), "{frame}");
        assert!(frame["data"].get("after").is_none(), "{frame}");
        if let Some(secret) = forbidden_substring {
            assert!(!frame.to_string().contains(secret), "{frame}");
        }
        let topic = frame["topic"].as_str().unwrap();
        assert!(
            remaining.remove(topic),
            "unexpected topic {topic} in {frame}"
        );
        frames.push(frame);
    }
    frames
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn live_rollups() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = setup(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        // Multi-level hierarchy: root <- mid <- child.
        let root = edit(json!({"title":"Root","teamId":"t"})).await;
        assert_eq!(root.0, 200, "{root:?}");
        let root_id = root.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let mid = edit(json!({"title":"Mid","parentTaskId":root_id,"teamId":"t"})).await;
        assert_eq!(mid.0, 200, "{mid:?}");
        let mid_id = mid.1["data"]["task"]["id"].as_str().unwrap().to_owned();

        let root_topic = format!("task:{root_id}");
        let mid_topic = format!("task:{mid_id}");
        let mut ws = ws_connect(addr, "other-secret", &["tasks", &root_topic, &mid_topic]).await;
        let mut ws_agent = ws_connect(addr, "runner-secret", &["user:agent"]).await;

        // Creating a grandchild refreshes tasks + every ancestor, without nudging user:agent.
        let child = edit(json!({
            "title":"Child",
            "parentTaskId":mid_id,
            "teamId":"t",
            "ownerAgentId":"agent",
            "paused":"hold"
        }))
        .await;
        assert_eq!(child.0, 200, "{child:?}");
        let child_id = child.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let child_thread = child.1["data"]["task"]["threadId"]
            .as_str()
            .unwrap()
            .to_owned();
        recv_topics(
            &mut ws,
            &["tasks", &mid_topic, &root_topic],
            "task.created",
            "task",
            &child_id,
            None,
        )
        .await;
        expect_no_ws(&mut ws).await;
        expect_no_ws(&mut ws_agent).await;

        // Editing child refreshes tasks + ancestors, not user:agent (paused unchanged).
        assert_eq!(
            edit(json!({"id":child_id,"title":"Child edited"})).await.0,
            200
        );
        recv_topics(
            &mut ws,
            &["tasks", &mid_topic, &root_topic],
            "task.changed",
            "task",
            &child_id,
            None,
        )
        .await;
        expect_no_ws(&mut ws).await;
        expect_no_ws(&mut ws_agent).await;

        // thread.message and thread.changed on child's thread refresh ancestors without tasks or private payloads.
        let sent = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":child_thread,"text":"Draft text"}),
        )
        .await;
        assert_eq!(sent.0, 200, "{sent:?}");
        recv_topics(
            &mut ws,
            &[&mid_topic, &root_topic],
            "thread.message",
            "thread",
            &child_thread,
            Some("Draft text"),
        )
        .await;
        assert_eq!(next_ws(&mut ws_agent).await["kind"], "inbox");
        expect_no_ws(&mut ws).await;
        expect_no_ws(&mut ws_agent).await;

        let adjusted = support::action(
            addr,
            "adjust_thread",
            Some("secret"),
            json!({"id":child_thread,"title":"Private heading"}),
        )
        .await;
        assert_eq!(adjusted.0, 200, "{adjusted:?}");
        recv_topics(
            &mut ws,
            &[&mid_topic, &root_topic],
            "thread.changed",
            "thread",
            &child_thread,
            Some("Private heading"),
        )
        .await;
        expect_no_ws(&mut ws).await;
        expect_no_ws(&mut ws_agent).await;

        // Explicit hold-lift resume (paused: "hold" -> null) nudges user:<ownerAgentId>
        // with task.changed after commit even when no inbox row is created.
        let inbox_before: i64 = db
            .read()
            .await
            .query_one("SELECT count(*) FROM inbox WHERE user_id='agent'", &[])
            .await
            .unwrap()
            .get(0);
        let resumed = edit(json!({"id":child_id,"paused":null})).await;
        assert_eq!(resumed.0, 200, "{resumed:?}");
        recv_topics(
            &mut ws,
            &["tasks", &mid_topic, &root_topic],
            "task.changed",
            "task",
            &child_id,
            None,
        )
        .await;
        let owner_frames = recv_topics(
            &mut ws_agent,
            &["user:agent"],
            "task.changed",
            "task",
            &child_id,
            None,
        )
        .await;
        let change_exists: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM changes WHERE id=$1 AND object='task' AND object_id=$2 AND kind='changed'",
                &[&owner_frames[0]["data"]["id"].as_str().unwrap(), &child_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(change_exists, 1);
        let inbox_after: i64 = db
            .read()
            .await
            .query_one("SELECT count(*) FROM inbox WHERE user_id='agent'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(inbox_after, inbox_before);

        // Idempotent replay of paused:null and unrelated edits must not nudge user:agent.
        assert_eq!(edit(json!({"id":child_id,"paused":null})).await.0, 200);
        assert_eq!(
            edit(json!({"id":child_id,"title":"No resume"})).await.0,
            200
        );
        for _ in 0..2 {
            recv_topics(
                &mut ws,
                &["tasks", &mid_topic, &root_topic],
                "task.changed",
                "task",
                &child_id,
                None,
            )
            .await;
        }
        expect_no_ws(&mut ws_agent).await;

        // Rollback after task_topics has staged events (inbox write fails inside tx) must publish nothing.
        assert_eq!(edit(json!({"id":child_id,"state":"accepted"})).await.0, 200);
        recv_topics(
            &mut ws,
            &["tasks", &mid_topic, &root_topic],
            "task.changed",
            "task",
            &child_id,
            None,
        )
        .await;
        assert_eq!(next_ws(&mut ws_agent).await["kind"], "inbox");
        assert_eq!(edit(json!({"id":child_id,"paused":"stopped"})).await.0, 200);
        recv_topics(
            &mut ws,
            &["tasks", &mid_topic, &root_topic],
            "task.changed",
            "task",
            &child_id,
            None,
        )
        .await;
        assert_eq!(next_ws(&mut ws_agent).await["kind"], "inbox");
        db.read()
            .await
            .batch_execute("ALTER TABLE inbox ADD CONSTRAINT reject CHECK(false) NOT VALID")
            .await
            .unwrap();
        assert_eq!(edit(json!({"id":child_id,"paused":null})).await.0, 503);
        let failed_edit = edit(json!({
            "title":"Rolled back",
            "parentTaskId":mid_id,
            "teamId":"t",
            "ownerAgentId":"agent",
            "state":"accepted"
        }))
        .await;
        assert_eq!(failed_edit.0, 503, "{failed_edit:?}");
        let failed_send = support::action(
            addr,
            "send_message",
            Some("secret"),
            json!({"threadId":child_thread,"text":"@Writer rolled back","refs":[{"kind":"mention","identityId":"agent","displayName":"Writer","sourceText":"@Writer"}]}),
        )
        .await;
        assert_eq!(failed_send.0, 503, "{failed_send:?}");
        expect_no_ws(&mut ws).await;
        expect_no_ws(&mut ws_agent).await;
        db.read()
            .await
            .batch_execute("ALTER TABLE inbox DROP CONSTRAINT reject")
            .await
            .unwrap();

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn document_privacy_cycles_and_shared_hosts() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = setup(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        db.read()
            .await
            .batch_execute(
                "INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,slot,parent_kind,parent_id,updated_by,created_at,updated_at) VALUES
                   ('doc_me','user','me','My Secret','','markdown','active','ordinary',NULL,NULL,'me','2025','2025'),
                   ('doc_bot','user','owned_bot','Bot Secret','','markdown','active','ordinary',NULL,NULL,'owned_bot','2025','2025');
                 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr_doc_root','team','t','me','[\"me\"]','2025','2025'),
                   ('thr_doc_me','document','doc_me','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr_doc_bot','document','doc_bot','me','[\"me\",\"owned_bot\"]','2025','2025'),
                   ('thr_shared','team','t','me','[\"me\"]','2025','2025'),
                   ('thr_sh_other','team','t','me','[\"me\"]','2025','2025'),
                   ('thr_cyc','team','t','me','[\"me\"]','2025','2025');
                 INSERT INTO tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at) VALUES
                   ('doc_root',NULL,'t','DocRoot','in_progress','thr_doc_root','2025','2025'),
                   ('doc_child','doc_root','t','DocChild','in_progress','thr_doc_me','2025','2025'),
                   ('doc_bot_child','doc_root','t','DocBotChild','in_progress','thr_doc_bot','2025','2025'),
                   ('sh_root',NULL,'t','ShRoot','in_progress','thr_sh_other','2025','2025'),
                   ('sh_parent','sh_root','t','ShParent','in_progress','thr_sh_other','2025','2025'),
                   ('sh_a','sh_parent','t','ShA','in_progress','thr_shared','2025','2025'),
                   ('sh_b','sh_parent','t','ShB','in_progress','thr_shared','2025','2025'),
                   ('sh_other_root',NULL,'t','ShOtherRoot','in_progress','thr_sh_other','2025','2025'),
                   ('sh_other_leaf','sh_other_root','t','ShOtherLeaf','in_progress','thr_shared','2025','2025'),
                   ('cyc_a',NULL,'t','CycA','in_progress','thr_cyc','2025','2025'),
                   ('cyc_b','cyc_a','t','CycB','in_progress','thr_cyc','2025','2025');
                 UPDATE tasks SET parent_task_id='cyc_b' WHERE id='cyc_a';",
            )
            .await
            .unwrap();

        // 1. Privacy for document discussions on task:<id>: owner & agent-owner see nudges,
        // non-owner sees nothing (even if listed in participants) and keeps task:<id> subscribed.
        let mut ws_me = ws_connect(addr, "secret", &["task:doc_root"]).await;
        let mut ws_other = ws_connect(addr, "other-secret", &["task:doc_root"]).await;

        assert_eq!(
            support::action(
                addr,
                "send_message",
                Some("secret"),
                json!({"threadId":"thr_doc_me","text":"Top secret"}),
            )
            .await
            .0,
            200
        );
        recv_topics(
            &mut ws_me,
            &["task:doc_root"],
            "thread.message",
            "thread",
            "thr_doc_me",
            Some("Top secret"),
        )
        .await;
        expect_no_ws(&mut ws_other).await;

        assert_eq!(
            support::action(
                addr,
                "adjust_thread",
                Some("secret"),
                json!({"id":"thr_doc_me","title":"Secret doc title"}),
            )
            .await
            .0,
            200
        );
        recv_topics(
            &mut ws_me,
            &["task:doc_root"],
            "thread.changed",
            "thread",
            "thr_doc_me",
            Some("Secret doc title"),
        )
        .await;
        expect_no_ws(&mut ws_other).await;

        assert_eq!(
            support::action(
                addr,
                "send_message",
                Some("secret"),
                json!({"threadId":"thr_doc_bot","text":"Owned bot note"}),
            )
            .await
            .0,
            200
        );
        recv_topics(
            &mut ws_me,
            &["task:doc_root"],
            "thread.message",
            "thread",
            "thr_doc_bot",
            Some("Owned bot note"),
        )
        .await;
        expect_no_ws(&mut ws_other).await;

        // Visible task edit proves ws_other stayed subscribed to task:doc_root.
        assert_eq!(
            edit(json!({"id":"doc_child","title":"Visible"})).await.0,
            200
        );
        recv_topics(
            &mut ws_me,
            &["task:doc_root"],
            "task.changed",
            "task",
            "doc_child",
            None,
        )
        .await;
        recv_topics(
            &mut ws_other,
            &["task:doc_root"],
            "task.changed",
            "task",
            "doc_child",
            None,
        )
        .await;
        expect_no_ws(&mut ws_other).await;

        // 2. Shared hosts: overlapping paths yield one update per task, never tasks.
        let shared_topics = [
            "task:sh_a",
            "task:sh_b",
            "task:sh_parent",
            "task:sh_root",
            "task:sh_other_leaf",
            "task:sh_other_root",
        ];
        let mut ws_shared = ws_connect(
            addr,
            "other-secret",
            &[
                "tasks",
                "task:sh_a",
                "task:sh_b",
                "task:sh_parent",
                "task:sh_root",
                "task:sh_other_leaf",
                "task:sh_other_root",
            ],
        )
        .await;
        assert_eq!(
            support::action(
                addr,
                "send_message",
                Some("secret"),
                json!({"threadId":"thr_shared","text":"Shared ping"}),
            )
            .await
            .0,
            200
        );
        recv_topics(
            &mut ws_shared,
            &shared_topics,
            "thread.message",
            "thread",
            "thr_shared",
            Some("Shared ping"),
        )
        .await;
        expect_no_ws(&mut ws_shared).await;

        assert_eq!(
            support::action(
                addr,
                "adjust_thread",
                Some("secret"),
                json!({"id":"thr_shared","pinned":true}),
            )
            .await
            .0,
            200
        );
        recv_topics(
            &mut ws_shared,
            &shared_topics,
            "thread.changed",
            "thread",
            "thr_shared",
            None,
        )
        .await;
        expect_no_ws(&mut ws_shared).await;

        // 3. Bounded cycle: damaged cyclic tree terminates and emits once per task.
        let mut ws_cyc = ws_connect(addr, "other-secret", &["task:cyc_a", "task:cyc_b"]).await;
        assert_eq!(
            edit(json!({"id":"cyc_a","title":"Cyclic edit"})).await.0,
            200
        );
        recv_topics(
            &mut ws_cyc,
            &["task:cyc_a", "task:cyc_b"],
            "task.changed",
            "task",
            "cyc_a",
            None,
        )
        .await;
        expect_no_ws(&mut ws_cyc).await;

        assert_eq!(
            support::action(
                addr,
                "send_message",
                Some("secret"),
                json!({"threadId":"thr_cyc","text":"Cycle msg"}),
            )
            .await
            .0,
            200
        );
        recv_topics(
            &mut ws_cyc,
            &["task:cyc_a", "task:cyc_b"],
            "thread.message",
            "thread",
            "thr_cyc",
            Some("Cycle msg"),
        )
        .await;
        expect_no_ws(&mut ws_cyc).await;

        // 4. Depth bound (32 hops): d33 reaches d1 (depth 32) and stops before d0 (depth 33).
        db.read()
            .await
            .batch_execute(
                "INSERT INTO tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at)
                 SELECT 'd' || n, CASE WHEN n = 0 THEN NULL ELSE 'd' || (n - 1) END,
                        't', 'Depth ' || n, 'in_progress', 'thr_sh_other', '2025', '2025'
                 FROM generate_series(0, 33) AS n;",
            )
            .await
            .unwrap();
        let mut ws_deep =
            ws_connect(addr, "other-secret", &["task:d33", "task:d1", "task:d0"]).await;
        assert_eq!(edit(json!({"id":"d33","title":"Deep edit"})).await.0, 200);
        recv_topics(
            &mut ws_deep,
            &["task:d33", "task:d1"],
            "task.changed",
            "task",
            "d33",
            None,
        )
        .await;
        expect_no_ws(&mut ws_deep).await;

        server.abort();
    });
}
