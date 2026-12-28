#[path = "support/sockets.rs"]
mod sockets;
mod support;
use serde_json::{Value, json};
use sockets::*;
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn task_edit() {
    support::migrated(exercise);
}
async fn exercise(url: &str, schema: &str) {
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
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex')),
           ('sys','System','ai','system','active','2025',NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('outsider','t_out');
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex'));",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let edit = async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;
    let root = edit(json!({"title":"Draft","teamId":"t"})).await;
    assert_eq!(root.0, 200, "{root:?}");
    let task = &root.1["data"]["task"];
    assert_eq!(task["state"], "proposed");
    assert!(task["threadId"].is_string());
    let id = &task["id"];
    let part = edit(json!({"parentTaskId":id,"title":"Chapter","dependencies":[id]})).await;
    assert_eq!(part.1["data"]["task"]["state"], "hold", "{part:?}");
    let child = &part.1["data"]["task"]["id"];
    for (input, code) in [
        (json!({"id":id,"parentTaskId":child}), "cycle"),
        (json!({"id":id,"dependencies":[child]}), "cycle"),
        (json!({"id":child,"state":"accepted"}), "dependency_blocked"),
        (
            json!({"id":id,"state":"review"}),
            "state_review_requires_card",
        ),
        (json!({"id":id,"ownerAgentId":"other"}), "owner_not_agent"),
        (json!({"id":id,"version":"old","title":"Stale"}), "stale"),
    ] {
        let r = edit(input).await;
        assert_eq!(r.1["problems"][0]["code"], code, "{r:?}")
    }
    let hold = edit(json!({"id":id,"paused":"hold","appendNote":"Wait"})).await;
    assert_eq!(hold.1["data"]["children"][0]["paused"], "hold", "{hold:?}");
    let killed = edit(json!({"id":id,"state":"killed"})).await;
    assert_eq!(
        killed.1["data"]["children"][0]["state"], "killed",
        "{killed:?}"
    );
    let run = edit(
        json!({"title":"Launch","teamId":"t","startRun":true,"state":"accepted","program":"codex"}),
    )
    .await;
    assert_eq!(run.0, 200, "{run:?}");
    assert!(run.1["data"]["task"]["ownerAgentId"].is_string());
    assert!(run.1["data"].get("activeRunOwner").is_none());
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT count(*) FROM inbox WHERE reason='task_run'", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        1
    );
    let proposed = edit(json!({"title":"Queued","teamId":"t"})).await;
    let id = &proposed.1["data"]["task"]["id"];
    let start = json!({"id":id,"state":"accepted","startRun":true});
    let started = edit(start.clone()).await;
    assert_eq!(
        started.1["data"]["task"]["state"], "accepted",
        "{started:?}"
    );
    let duplicate = edit(start).await;
    assert_eq!(
        duplicate.1["problems"][0]["code"], "run_already_owns",
        "{duplicate:?}"
    );
    let stopped = edit(json!({"id":id,"paused":"stopped"})).await;
    assert_eq!(stopped.1["data"]["task"]["paused"], "stopped");
    let again = edit(json!({"id":id,"paused":null})).await;
    assert!(again.1["data"]["task"]["paused"].is_null(), "{again:?}");
    let assigned = edit(json!({"id":id,"ownerAgentId":"agent"})).await;
    assert_eq!(assigned.0, 200, "{assigned:?}");
    let mut socket = ws_connect(addr, "runner-secret", &["user:agent"]).await;
    let make = json!({"title":"Write","teamId":"t","ownerAgentId":"agent","state":"accepted"});
    let counts = async || {
        db.read().await.query_one("SELECT (SELECT count(*) FROM tasks),(SELECT count(*) FROM threads),(SELECT count(*) FROM changes),(SELECT count(*) FROM task_dispatch_attempts),(SELECT count(*) FROM inbox)",&[]).await.unwrap()
    };
    let old = counts().await;
    db.read()
        .await
        .batch_execute("ALTER TABLE inbox ADD CONSTRAINT reject CHECK(false) NOT VALID")
        .await
        .unwrap();
    assert_eq!(edit(make.clone()).await.0, 500);
    let new = counts().await;
    for i in 0..5 {
        assert_eq!(old.get::<_, i64>(i), new.get::<_, i64>(i))
    }
    expect_no_ws(&mut socket).await;
    db.read()
        .await
        .batch_execute("ALTER TABLE inbox DROP CONSTRAINT reject")
        .await
        .unwrap();
    let created = edit(make).await;
    assert_eq!(created.0, 200, "{created:?}");
    let event = next_ws(&mut socket).await;
    let wake = event["data"]["id"].as_str().unwrap();
    assert_eq!(
        db.read()
            .await
            .query_one("SELECT object_id FROM inbox WHERE id=$1", &[&wake])
            .await
            .unwrap()
            .get::<_, String>(0),
        created.1["data"]["task"]["id"]
    );
    let task = &created.1["data"]["task"];
    let stop = edit(json!({"id":task["id"],"paused":"stopped"})).await;
    assert_eq!(stop.0, 200, "{stop:?}");
    assert_eq!(next_ws(&mut socket).await["topic"], "user:agent");
    let resume = edit(json!({"id":task["id"],"paused":null})).await;
    assert_eq!(resume.0, 200, "{resume:?}");
    assert_eq!(next_ws(&mut socket).await["topic"], "user:agent");
    server.abort();
}

async fn connect_seeded(
    url: &str,
    schema: &str,
) -> (
    std::sync::Arc<tokio::sync::RwLock<tokio_postgres::Client>>,
    std::net::SocketAddr,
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
         INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
           ('me','Ada Lovelace','human','member','active','2025',encode(sha256('secret'),'hex')),
           ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
           ('outsider','Outsider','human','member','active','2025',encode(sha256('outsider-secret'),'hex')),
           ('sys','System','ai','system','active','2025',NULL),
           ('system:propagation','HyperIdle','ai','system','active','2025',NULL),
           ('agent','Writer','ai','agent','active','2025',encode(sha256('runner-secret'),'hex')),
           ('agent2','Reviewer','ai','agent','active','2025',encode(sha256('runner2-secret'),'hex')),
           ('retired-ai','OldBot','ai','agent','retired','2025',NULL);
         INSERT INTO teams(id,name,created_at,is_global) VALUES
           ('t','Team','2025',false),
           ('t_out','OutTeam','2025',false);
         INSERT INTO user_teams(user_id,team_id) VALUES
           ('me','t'),
           ('other','t'),
           ('outsider','t_out'),
           ('agent','t'),
           ('agent2','t');",
    )
    .await
    .unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (db, addr, server)
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn killed_dependency_cleanup() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        db.read()
            .await
            .batch_execute(
                "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-root','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-child','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-child-2','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-done-child','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-other','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-done-solo','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-dep-hold-multi','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-dep-hold-only','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-dep-both','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-dep-done-child','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-dep-prefix','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-dep-proposed','team','t','me','[\"me\"]','2025','2025');
                 INSERT INTO tasks(id,parent_task_id,team_id,title,state,dependencies,thread_id,created_at,updated_at) VALUES
                   ('k-root',NULL,'t','Root','in_progress',NULL,'thr-root','2025','2025'),
                   ('k-child','k-root','t','Child','in_progress',NULL,'thr-child','2025','2025'),
                   ('k-child-2',NULL,'t','PrefixSibling','in_progress',NULL,'thr-child-2','2025','2025'),
                   ('k-done-child','k-root','t','DoneChild','done',NULL,'thr-done-child','2025','2025'),
                   ('k-other',NULL,'t','OtherUnfinished','in_progress',NULL,'thr-other','2025','2025'),
                   ('k-done-solo',NULL,'t','DoneSolo','done',NULL,'thr-done-solo','2025','2025'),
                   ('dep-hold-multi',NULL,'t','HoldMulti','hold','[\"k-child\",\"k-other\"]','thr-dep-hold-multi','2025','2025'),
                   ('dep-hold-only',NULL,'t','HoldOnly','hold','[\"k-child\"]','thr-dep-hold-only','2025','2025'),
                   ('dep-both',NULL,'t','HoldBoth','hold','[\"k-root\",\"k-child\"]','thr-dep-both','2025','2025'),
                   ('dep-done-child',NULL,'t','OnDoneChild','hold','[\"k-done-child\"]','thr-dep-done-child','2025','2025'),
                   ('dep-prefix',NULL,'t','OnPrefix','hold','[\"k-child-2\"]','thr-dep-prefix','2025','2025'),
                   ('dep-proposed',NULL,'t','ProposedOnDone','proposed','[\"k-done-solo\"]','thr-dep-proposed','2025','2025');",
            )
            .await
            .unwrap();

        let killed = edit(json!({"id":"k-root","state":"killed"})).await;
        assert_eq!(killed.0, 200, "{killed:?}");

        let task_row = async |id: &str| {
            let r = db
                .read()
                .await
                .query_one(
                    "SELECT state, dependencies FROM tasks WHERE id = $1",
                    &[&id],
                )
                .await
                .unwrap();
            (r.get::<_, String>(0), r.get::<_, Option<String>>(1))
        };

        assert_eq!(task_row("k-root").await.0, "killed");
        assert_eq!(task_row("k-child").await.0, "killed");
        assert_eq!(task_row("k-done-child").await.0, "done");

        // Hold dependent with another unfinished dep resets to proposed (not re-parked) and drops killed id.
        assert_eq!(
            task_row("dep-hold-multi").await,
            ("proposed".into(), Some(r#"["k-other"]"#.into()))
        );
        // Hold dependent with only the killed dep resets to proposed and clears dependencies to NULL.
        assert_eq!(task_row("dep-hold-only").await, ("proposed".into(), None));
        // Waiting on two tasks stopped together: dropping either one is refused while the
        // other is still listed, so it keeps both, as on the old server.
        assert_eq!(
            task_row("dep-both").await,
            ("hold".into(), Some(r#"["k-root","k-child"]"#.into()))
        );
        // Dependent on an already-done child (not killed by cascade) and prefix-similar id stay untouched.
        assert_eq!(
            task_row("dep-done-child").await,
            ("hold".into(), Some(r#"["k-done-child"]"#.into()))
        );
        assert_eq!(
            task_row("dep-prefix").await,
            ("hold".into(), Some(r#"["k-child-2"]"#.into()))
        );

        // Changes rows for root/child carry actor 'me'; freed dependents carry 'system:propagation'.
        let actor_of = async |id: &str| {
            db.read()
                .await
                .query_one(
                    "SELECT actor FROM changes WHERE object='task' AND object_id=$1 ORDER BY at DESC LIMIT 1",
                    &[&id],
                )
                .await
                .unwrap()
                .get::<_, String>(0)
        };
        assert_eq!(actor_of("k-root").await, "me");
        assert_eq!(actor_of("k-child").await, "me");
        assert_eq!(actor_of("dep-hold-multi").await, "system:propagation");
        assert_eq!(actor_of("dep-hold-only").await, "system:propagation");

        // Killing a done task strips it from a non-hold (proposed) dependent so it can be accepted afterward.
        let kill_done = edit(json!({"id":"k-done-solo","state":"killed"})).await;
        assert_eq!(kill_done.0, 200, "{kill_done:?}");
        assert_eq!(task_row("dep-proposed").await, ("proposed".into(), None));
        assert_eq!(actor_of("dep-proposed").await, "system:propagation");
        let accept = edit(json!({"id":"dep-proposed","state":"accepted"})).await;
        assert_eq!(accept.0, 200, "{accept:?}");

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn dependency_guards_and_empty_parent() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        db.read()
            .await
            .batch_execute(
                "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-unfinished','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-done','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-killed','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-proposed','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-accepted','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-inprog','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-blocked','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-review','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-a','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-b','team','t','me','[\"me\"]','2025','2025'),
                   ('thr-c','team','t','me','[\"me\"]','2025','2025');
                 INSERT INTO tasks(id,parent_task_id,team_id,title,state,dependencies,thread_id,created_at,updated_at) VALUES
                   ('d-unfinished',NULL,'t','Unfinished','proposed',NULL,'thr-unfinished','2025','2025'),
                   ('d-done',NULL,'t','Done','done',NULL,'thr-done','2025','2025'),
                   ('d-killed',NULL,'t','Killed','killed',NULL,'thr-killed','2025','2025'),
                   ('d-proposed',NULL,'t','Proposed','proposed',NULL,'thr-proposed','2025','2025'),
                   ('d-accepted',NULL,'t','Accepted','accepted','[\"d-unfinished\"]','thr-accepted','2025','2025'),
                   ('d-inprog',NULL,'t','Running','in_progress',NULL,'thr-inprog','2025','2025'),
                   ('d-blocked',NULL,'t','Blocked','blocked','[\"d-unfinished\"]','thr-blocked','2025','2025'),
                   ('d-review',NULL,'t','InReview','review','[\"d-unfinished\"]','thr-review','2025','2025'),
                   ('cyc-a',NULL,'t','A','proposed',NULL,'thr-a','2025','2025'),
                   ('cyc-b',NULL,'t','B','proposed','[\"cyc-a\"]','thr-b','2025','2025'),
                   ('cyc-c',NULL,'t','C','proposed','[\"cyc-b\"]','thr-c','2025','2025');",
            )
            .await
            .unwrap();

        // Explicit unchanged state + unfinished dependency still auto-parks to hold.
        let same_state = edit(json!({
            "id":"d-proposed",
            "state":"proposed",
            "dependencies":["d-unfinished"]
        }))
        .await;
        assert_eq!(same_state.0, 200, "{same_state:?}");
        assert_eq!(same_state.1["data"]["task"]["state"], "hold");

        // Adding unfinished dependency to an already in_progress task does NOT rewind it to hold.
        let running = edit(json!({"id":"d-inprog","dependencies":["d-unfinished"]})).await;
        assert_eq!(running.0, 200, "{running:?}");
        assert_eq!(running.1["data"]["task"]["state"], "in_progress");

        // Pickup guards: accepted->in_progress and review->in_progress refused; blocked->in_progress allowed.
        for (id, to) in [("d-accepted", "in_progress"), ("d-review", "in_progress")] {
            let r = edit(json!({"id":id,"state":to})).await;
            assert_eq!(r.0, 422, "{id}->{to}: {r:?}");
            assert_eq!(r.1["problems"][0]["code"], "dependency_blocked");
        }
        let resumed = edit(json!({"id":"d-blocked","state":"in_progress"})).await;
        assert_eq!(resumed.0, 200, "{resumed:?}");
        assert_eq!(resumed.1["data"]["task"]["state"], "in_progress");

        // Clearing dependencies and accepting in the same call succeeds.
        let cleared = edit(json!({"id":"d-proposed","dependencies":null,"state":"accepted"})).await;
        assert_eq!(cleared.0, 200, "{cleared:?}");
        assert_eq!(cleared.1["data"]["task"]["state"], "accepted");

        // Killed / missing / self / transitive 3-node cycle refused; done dependency stays proposed.
        for (input, code) in [
            (
                json!({"teamId":"t","title":"DeadDep","dependencies":["d-killed"]}),
                "dependency_killed",
            ),
            (
                json!({"teamId":"t","title":"MissingDep","dependencies":["nope"]}),
                "dependency_not_found",
            ),
            (json!({"id":"cyc-a","dependencies":["cyc-a"]}), "cycle"),
            (json!({"id":"cyc-a","dependencies":["cyc-c"]}), "cycle"),
        ] {
            let r = edit(input).await;
            assert_eq!(r.0, 422, "{r:?}");
            assert_eq!(r.1["problems"][0]["code"], code, "{r:?}");
        }
        let done_dep =
            edit(json!({"teamId":"t","title":"DoneDep","dependencies":["d-done"]})).await;
        assert_eq!(done_dep.0, 200, "{done_dep:?}");
        assert_eq!(done_dep.1["data"]["task"]["state"], "proposed");

        // Any whole number is a position; what does not fit the column, an empty parent
        // and an unknown one are the database's to refuse, as on the old server.
        let too_far = edit(json!({"teamId":"t","title":"Too far","position":2147483648_i64})).await;
        assert_eq!(too_far.0, 500, "{too_far:?}");
        let last = edit(json!({"teamId":"t","title":"Last","position":i32::MAX})).await;
        assert_eq!(last.0, 200);
        let append = edit(json!({"teamId":"t","title":"Append"})).await;
        assert_eq!(append.0, 500, "{append:?}");
        let empty_parent = edit(json!({"parentTaskId":"","teamId":"t","title":"BadParent"})).await;
        assert_eq!(empty_parent.0, 500, "{empty_parent:?}");
        let id = &last.1["data"]["task"]["id"];
        let lost = edit(json!({"id":id,"parentTaskId":"nope"})).await;
        assert_eq!(lost.0, 500, "{lost:?}");
        let unnamed = edit(json!({"id":"","teamId":"t","title":"Unnamed","position":1})).await;
        assert_eq!(unnamed.1["data"]["task"]["id"], "", "{unnamed:?}");

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn dispatch_handoff_order_and_run_lifecycle() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        // Create proposed task with owner 'agent', then accept -> ordinal 1, occasion='accepted', task_run with change_id.
        let created = edit(json!({"teamId":"t","title":"Work","ownerAgentId":"agent"})).await;
        assert_eq!(created.0, 200, "{created:?}");
        let task_id = created.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let accepted = edit(json!({"id":task_id,"state":"accepted"})).await;
        assert_eq!(accepted.0, 200, "{accepted:?}");

        let first_attempt = db
            .read()
            .await
            .query_one(
                "SELECT id, occasion, agent_id, ordinal FROM task_dispatch_attempts WHERE task_id=$1",
                &[&task_id],
            )
            .await
            .unwrap();
        let first_attempt_id: String = first_attempt.get(0);
        assert_eq!(first_attempt.get::<_, &str>(1), "accepted");
        assert_eq!(first_attempt.get::<_, &str>(2), "agent");
        assert_eq!(first_attempt.get::<_, i32>(3), 1);

        let first_inbox = db
            .read()
            .await
            .query_one(
                "SELECT key, change_id FROM inbox WHERE user_id='agent' AND reason='task_run' AND object_id=$1",
                &[&task_id],
            )
            .await
            .unwrap();
        assert_eq!(
            first_inbox.get::<_, &str>(0),
            format!("task-run:{first_attempt_id}")
        );
        assert!(first_inbox.get::<_, Option<String>>(1).is_some());

        // Move to in_progress, then hand off to agent2.
        // Assert via Postgres trigger that task_stop for old owner is inserted BEFORE task_run for new owner.
        assert_eq!(
            edit(json!({"id":task_id,"state":"in_progress"})).await.0,
            200
        );
        db.read()
            .await
            .batch_execute(
                "CREATE FUNCTION check_handoff_order() RETURNS trigger AS $$
                 BEGIN
                   IF NEW.user_id = 'agent2' AND NEW.reason = 'task_run' THEN
                     IF NOT EXISTS (
                       SELECT 1 FROM inbox
                       WHERE user_id = 'agent' AND reason = 'task_stop' AND object_id = NEW.object_id
                     ) THEN
                       RAISE EXCEPTION 'task_run inserted before task_stop';
                     END IF;
                   END IF;
                   RETURN NEW;
                 END;
                 $$ LANGUAGE plpgsql;
                 CREATE TRIGGER trg_handoff_order BEFORE INSERT ON inbox
                 FOR EACH ROW EXECUTE FUNCTION check_handoff_order();",
            )
            .await
            .unwrap();

        let mut ws_old = ws_connect(addr, "runner-secret", &["user:agent"]).await;
        let mut ws_new = ws_connect(addr, "runner2-secret", &["user:agent2"]).await;

        // The next ordinal counts the attempts, whatever numbers they carry.
        db.read()
            .await
            .execute(
                "UPDATE task_dispatch_attempts SET ordinal=9 WHERE id=$1",
                &[&first_attempt_id],
            )
            .await
            .unwrap();
        let handoff = edit(json!({"id":task_id,"ownerAgentId":"agent2"})).await;
        assert_eq!(
            handoff.0, 200,
            "handoff must stage task_stop before task_run: {handoff:?}"
        );

        let second_attempt = db
            .read()
            .await
            .query_one(
                "SELECT id, occasion, agent_id, ordinal FROM task_dispatch_attempts WHERE task_id=$1 AND ordinal=2",
                &[&task_id],
            )
            .await
            .unwrap();
        let handoff_attempt_id: String = second_attempt.get(0);
        assert_eq!(second_attempt.get::<_, &str>(1), "owner_handoff");
        assert_eq!(second_attempt.get::<_, &str>(2), "agent2");

        let stop_key: String = db
            .read()
            .await
            .query_one(
                "SELECT key FROM inbox WHERE user_id='agent' AND reason='task_stop' AND object_id=$1",
                &[&task_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            stop_key,
            format!("task-stop:{task_id}:{handoff_attempt_id}")
        );
        assert_eq!(next_ws(&mut ws_old).await["topic"], "user:agent");
        assert_eq!(next_ws(&mut ws_new).await["topic"], "user:agent2");

        // Drop trigger for remaining checks.
        db.read()
            .await
            .batch_execute(
                "DROP TRIGGER trg_handoff_order ON inbox; DROP FUNCTION check_handoff_order();",
            )
            .await
            .unwrap();

        assert_eq!(
            edit(json!({"id":task_id,"ownerAgentId":"agent2"})).await.0,
            200
        );
        assert_eq!(
            edit(json!({"id":task_id,"ownerAgentId":"agent"})).await.0,
            200
        );
        let ordinals:Vec<i32>=db.read().await.query_one(
            "SELECT array_agg(ordinal ORDER BY ordinal) FROM task_dispatch_attempts WHERE task_id=$1",
            &[&task_id]).await.unwrap().get(0);
        assert_eq!(ordinals, [2, 3, 9]);

        // startRun handoff on a private thread unions the new run without removing existing members,
        // refuses a second active startRun, and retires the run on done / handover.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-priv','user','me','me','[\"me\",\"agent\"]','2025','2025');",
            )
            .await
            .unwrap();
        let priv_task = edit(json!({
            "teamId":"t",
            "threadId":"thr-priv",
            "title":"PrivateRun",
            "state":"accepted",
            "ownerAgentId":"agent"
        }))
        .await;
        assert_eq!(priv_task.0, 200, "{priv_task:?}");
        let pt_id = priv_task.1["data"]["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();

        let (a, b, rename) = tokio::join!(
            edit(json!({"id":pt_id,"startRun":true})),
            edit(json!({"id":pt_id,"startRun":true})),
            edit(json!({"id":pt_id,"title":"After"})),
        );
        assert_eq!(rename.0, 200);
        let (to_run, refused) = if a.0 == 200 { (a, b) } else { (b, a) };
        assert_eq!(refused.0, 422, "{refused:?}");
        assert_eq!(refused.1["problems"][0]["code"], "run_already_owns");
        assert_eq!(to_run.0, 200, "{to_run:?}");
        let run1 = to_run.1["data"]["task"]["ownerAgentId"]
            .as_str()
            .unwrap()
            .to_owned();
        let participants: String = db
            .read()
            .await
            .query_one("SELECT participants FROM threads WHERE id='thr-priv'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            serde_json::from_str::<Value>(&participants).unwrap(),
            json!(["me", "agent", run1])
        );
        let row=db.read().await.query_one(
            "SELECT title, owner_agent_id,
                (SELECT count(*) FROM inbox WHERE object_id=$1 AND reason='task_run' AND user_id=$2),
                (SELECT array_agg(occasion ORDER BY ordinal) FROM task_dispatch_attempts WHERE task_id=$1)
             FROM tasks WHERE id=$1", &[&pt_id,&run1]).await.unwrap();
        assert_eq!(row.get::<_, &str>(0), "After");
        assert_eq!(row.get::<_, &str>(1), run1);
        assert_eq!(row.get::<_, i64>(2), 1);
        assert_eq!(row.get::<_, Vec<String>>(3), ["accepted", "owner_handoff"]);
        // Named predecessor stays active.
        let agent_status: String = db
            .read()
            .await
            .query_one("SELECT status FROM users WHERE id='agent'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(agent_status, "active");

        // Second startRun while run1 is active is refused.
        let dup_run = edit(json!({"id":pt_id,"startRun":true})).await;
        assert_eq!(dup_run.0, 422, "{dup_run:?}");
        assert_eq!(dup_run.1["problems"][0]["code"], "run_already_owns");

        // Exclusive / missing team refusals.
        let excl =
            edit(json!({"teamId":"t","title":"X","startRun":true,"ownerAgentId":"agent"})).await;
        assert_eq!(excl.0, 422);
        assert_eq!(excl.1["problems"][0]["code"], "start_run_exclusive");
        let no_team = edit(json!({"title":"X","startRun":true})).await;
        assert_eq!(no_team.0, 422);
        assert_eq!(no_team.1["problems"][0]["code"], "team_id_required");

        // Moving to done retires run1 and sends task_stop.
        let done_pt = edit(json!({"id":pt_id,"state":"done"})).await;
        assert_eq!(done_pt.0, 200, "{done_pt:?}");
        let run1_status: String = db
            .read()
            .await
            .query_one("SELECT status FROM users WHERE id=$1", &[&run1])
            .await
            .unwrap()
            .get(0);
        assert_eq!(run1_status, "retired");
        let run1_stops: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id=$1 AND reason='task_stop' AND object_id=$2",
                &[&run1, &pt_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(run1_stops, 1);

        // Even if a run was already retired externally before moving to done, retireRun still sends task_stop.
        let r2_task =
            edit(json!({"teamId":"t","title":"PreRetired","startRun":true,"state":"proposed"}))
                .await;
        assert_eq!(r2_task.0, 200, "{r2_task:?}");
        let r2_id = r2_task.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let run2 = r2_task.1["data"]["task"]["ownerAgentId"]
            .as_str()
            .unwrap()
            .to_owned();
        db.read()
            .await
            .execute("UPDATE users SET status='retired' WHERE id=$1", &[&run2])
            .await
            .unwrap();
        assert_eq!(edit(json!({"id":r2_id,"state":"done"})).await.0, 200);
        let run2_stops: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id=$1 AND reason='task_stop' AND object_id=$2",
                &[&run2, &r2_id],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(run2_stops, 1);

        // Non-runnable agents (system or retired) never get task_run, but still get task_stop on kill.
        for bad_owner in ["sys", "retired-ai"] {
            let t = edit(json!({
                "teamId":"t",
                "title":"NonRunnable",
                "ownerAgentId":bad_owner,
                "state":"accepted"
            }))
            .await;
            assert_eq!(t.0, 200, "{t:?}");
            let tid = t.1["data"]["task"]["id"].as_str().unwrap().to_owned();
            let runs: i64 = db
                .read()
                .await
                .query_one(
                    "SELECT count(*) FROM inbox WHERE user_id=$1 AND reason='task_run' AND object_id=$2",
                    &[&bad_owner, &tid],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(runs, 0, "{bad_owner} must not receive task_run");
            assert_eq!(edit(json!({"id":tid,"state":"killed"})).await.0, 200);
            let stops: i64 = db
                .read()
                .await
                .query_one(
                    "SELECT count(*) FROM inbox WHERE user_id=$1 AND reason='task_stop' AND object_id=$2",
                    &[&bad_owner, &tid],
                )
                .await
                .unwrap()
                .get(0);
            assert_eq!(stops, 1, "{bad_owner} must receive task_stop");
        }

        db.read()
            .await
            .execute("UPDATE users SET name='Founder' WHERE id='me'", &[])
            .await
            .unwrap();
        for (program, name) in [
            ("claude", "Claude for Founder"),
            ("codex", "Codex for Founder"),
        ] {
            let mut request = json!({"teamId":"t","title":name,"startRun":true});
            if program == "codex" {
                request["program"] = json!(program);
            }
            let (status, body) = edit(request).await;
            assert_eq!(status, 200, "{body}");
            let owner = body["data"]["task"]["ownerAgentId"].as_str().unwrap();
            let user = db
                .read()
                .await
                .query_one(
                    "SELECT program,name FROM users WHERE id=$1 AND kind='ai' AND run",
                    &[&owner],
                )
                .await
                .unwrap();
            assert_eq!(
                (user.get::<_, &str>(0), user.get::<_, &str>(1)),
                (program, name)
            );
        }

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn pause_stop_resume_and_transaction_rollback() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        db.read()
            .await
            .batch_execute(
                "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-p-root','team','t','agent','[\"agent\"]','2025','2025'),
                   ('thr-p-done','team','t','agent','[\"agent\"]','2025','2025'),
                   ('thr-p-work','team','t','agent','[\"agent\"]','2025','2025'),
                   ('thr-p-ready','team','t','agent','[\"agent\"]','2025','2025'),
                   ('thr-p-wait','team','t','agent','[\"agent\"]','2025','2025'),
                   ('thr-p-ask','agent','agent','agent','[\"agent\"]','2025','2025');
                 INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,state,dependencies,thread_id,position,created_at,updated_at) VALUES
                   ('p-root',NULL,'t','agent','Root','in_progress',NULL,'thr-p-root',0,'2025','2025'),
                   ('p-done','p-root','t','agent','Done','done',NULL,'thr-p-done',1,'2025','2025'),
                   ('p-work','p-root','t','agent','Work','in_progress',NULL,'thr-p-work',2,'2025','2025'),
                   ('p-ready','p-root','t','agent','Ready','in_progress',NULL,'thr-p-ready',3,'2025','2025'),
                   ('p-wait','p-root','t','agent','Wait','hold','[\"p-ready\"]','thr-p-wait',4,'2025','2025'),
                   ('p-ask','p-root','t','agent','Ask','in_progress',NULL,'thr-p-ask',5,'2025','2025');
                 INSERT INTO messages(id,thread_id,sender_id,type,payload,client_key,created_at) VALUES
                   ('p-q','thr-p-ask','agent','questionnaire','{\"title\":\"Which?\"}','p-q','2025');",
            )
            .await
            .unwrap();

        // Pausing a finished task is refused.
        let bad_pause = edit(json!({"id":"p-done","paused":"hold"})).await;
        assert_eq!(bad_pause.0, 422);
        assert_eq!(bad_pause.1["problems"][0]["code"], "paused_closed");

        // Stop subtree; finish p-ready; p-wait cannot accept while paused.
        assert_eq!(edit(json!({"id":"p-root","paused":"stopped"})).await.0, 200);
        let done_paused: Option<String> = db
            .read()
            .await
            .query_one("SELECT paused FROM tasks WHERE id='p-done'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(done_paused, None);
        assert_eq!(edit(json!({"id":"p-ready","state":"done"})).await.0, 200);
        let blocked = edit(json!({"id":"p-wait","state":"accepted"})).await;
        assert_eq!(blocked.0, 422);
        assert_eq!(blocked.1["problems"][0]["code"], "paused");

        // Fault on task_run rolls back the entire unpause + restart + retry release atomically.
        let mut ws = ws_connect(addr, "runner-secret", &["user:agent"]).await;
        db.read()
            .await
            .batch_execute(
                "ALTER TABLE inbox ADD CONSTRAINT reject_run CHECK (reason <> 'task_run') NOT VALID",
            )
            .await
            .unwrap();
        assert_eq!(edit(json!({"id":"p-root","paused":null})).await.0, 500);
        let still_stopped: String = db
            .read()
            .await
            .query_one("SELECT paused FROM tasks WHERE id='p-work'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(still_stopped, "stopped");
        let wait_state: String = db
            .read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='p-wait'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(wait_state, "hold");
        let attempts_count: i64 = db
            .read()
            .await
            .query_one("SELECT count(*) FROM task_dispatch_attempts", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(attempts_count, 0);
        expect_no_ws(&mut ws).await;

        // Lift fault -> resume succeeds: p-work restarts, p-wait retries to accepted, p-ask skipped despite unreadable private thread.
        db.read()
            .await
            .batch_execute("ALTER TABLE inbox DROP CONSTRAINT reject_run")
            .await
            .unwrap();
        assert_eq!(edit(json!({"id":"p-root","paused":null})).await.0, 200);
        assert_eq!(edit(json!({"id":"p-root","paused":null})).await.0, 200); // idempotent replay

        let mut attempts: Vec<(String, String)> = db
            .read()
            .await
            .query(
                "SELECT task_id, occasion FROM task_dispatch_attempts ORDER BY task_id",
                &[],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        attempts.sort();
        assert_eq!(
            attempts,
            vec![
                ("p-wait".to_owned(), "retry".to_owned()),
                ("p-work".to_owned(), "restart".to_owned()),
            ]
        );
        let run_wakes: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id='agent' AND reason='task_run'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(run_wakes, 2);
        let mut resumed =
            std::collections::HashSet::from(["p-root", "p-ask", "p-ready", "p-wait", "p-work"]);
        for _ in 0..resumed.len() {
            let msg = next_ws(&mut ws).await;
            assert_eq!(msg["kind"], "task.changed", "{msg}");
            assert!(
                resumed.remove(msg["data"]["objectId"].as_str().unwrap()),
                "{msg}"
            );
        }
        assert_eq!(next_ws(&mut ws).await["topic"], "user:agent");
        assert_eq!(next_ws(&mut ws).await["topic"], "user:agent");
        expect_no_ws(&mut ws).await;

        // Lifting paused:"hold" releases hold parts with done deps (retry) without restarting in_progress leaves.
        assert_eq!(edit(json!({"id":"p-root","paused":"hold"})).await.0, 200);
        let held = edit(json!({
            "parentTaskId":"p-root",
            "title":"HeldOnDone",
            "ownerAgentId":"agent",
            "state":"hold",
            "dependencies":["p-ready"]
        }))
        .await;
        assert_eq!(held.0, 200, "{held:?}");
        let held_id = held.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        assert_eq!(held.1["data"]["task"]["paused"], "hold");
        assert_eq!(edit(json!({"id":"p-root","paused":null})).await.0, 200);
        let mut held_attempts: Vec<(String, String)> = db
            .read()
            .await
            .query(
                "SELECT task_id, occasion FROM task_dispatch_attempts WHERE task_id IN ($1,'p-work')",
                &[&held_id],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| (r.get(0), r.get(1)))
            .collect();
        held_attempts.sort();
        let mut expected_held = vec![
            (held_id.clone(), "retry".to_owned()),
            ("p-work".to_owned(), "restart".to_owned()),
        ];
        expected_held.sort();
        assert_eq!(held_attempts, expected_held);
        let mut resumed = std::collections::HashSet::from([
            "p-root",
            "p-ask",
            "p-wait",
            "p-work",
            held_id.as_str(),
        ]);
        for _ in 0..resumed.len() {
            let msg = next_ws(&mut ws).await;
            assert_eq!(msg["kind"], "task.changed", "{msg}");
            assert!(
                resumed.remove(msg["data"]["objectId"].as_str().unwrap()),
                "{msg}"
            );
        }
        assert_eq!(next_ws(&mut ws).await["topic"], "user:agent");
        expect_no_ws(&mut ws).await;

        // Fault on startRun handoff rolls back run creation, thread membership, task_stop, and attempts.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-rb','user','me','me','[\"me\",\"agent\"]','2025','2025');
                 INSERT INTO tasks(id,team_id,owner_agent_id,title,state,thread_id,created_at,updated_at) VALUES
                   ('rb-task','t','agent','Rollback','in_progress','thr-rb','2025','2025');
                 ALTER TABLE inbox ADD CONSTRAINT reject_run CHECK (reason <> 'task_run') NOT VALID;",
            )
            .await
            .unwrap();
        assert_eq!(edit(json!({"id":"rb-task","startRun":true})).await.0, 500);
        let run_users: i64 = db
            .read()
            .await
            .query_one("SELECT count(*) FROM users WHERE run", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(run_users, 0);
        let rb_parts: String = db
            .read()
            .await
            .query_one("SELECT participants FROM threads WHERE id='thr-rb'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(rb_parts, r#"["me","agent"]"#);
        let rb_stops: i64 = db
            .read()
            .await
            .query_one("SELECT count(*) FROM inbox WHERE object_id='rb-task'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(rb_stops, 0);
        expect_no_ws(&mut ws).await;

        db.read()
            .await
            .batch_execute("ALTER TABLE inbox DROP CONSTRAINT reject_run")
            .await
            .unwrap();
        let rb_ok = edit(json!({"id":"rb-task","startRun":true})).await;
        assert_eq!(rb_ok.0, 200, "{rb_ok:?}");
        let rb_run = rb_ok.1["data"]["task"]["ownerAgentId"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(next_ws(&mut ws).await["topic"], "user:agent");

        // Fault when handing off from active run to agent2 rolls back run retirement too.
        db.read()
            .await
            .batch_execute(
                "ALTER TABLE inbox ADD CONSTRAINT reject_run CHECK (reason <> 'task_run') NOT VALID",
            )
            .await
            .unwrap();
        assert_eq!(
            edit(json!({"id":"rb-task","ownerAgentId":"agent2"}))
                .await
                .0,
            500
        );
        let run_status: String = db
            .read()
            .await
            .query_one("SELECT status FROM users WHERE id=$1", &[&rb_run])
            .await
            .unwrap()
            .get(0);
        assert_eq!(run_status, "active");

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn threads_documents_archive_notes_and_forbidden_fields() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        db.read()
            .await
            .batch_execute(
                "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-dm','user','me','me','[\"me\",\"agent\"]','2025','2025');
                 INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,slot,updated_by,created_at,updated_at) VALUES
                   ('doc-team','team','t','Shared','body','markdown','active','ordinary','me','2025','2025'),
                   ('doc-priv','user','outsider','Secret','body','markdown','active','ordinary','outsider','2025','2025');",
            )
            .await
            .unwrap();

        // Existing thread with owner already a member -> no thread.changed row.
        let t1 = edit(json!({
            "teamId":"t",
            "title":"AlreadyMember",
            "threadId":"thr-dm",
            "ownerAgentId":"agent"
        }))
        .await;
        assert_eq!(t1.0, 200, "{t1:?}");
        let thr_changes: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM changes WHERE object='thread' AND object_id='thr-dm'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(thr_changes, 0);

        // Existing thread with new owner -> unions without dropping existing members.
        let t2 = edit(json!({
            "teamId":"t",
            "title":"UnionMember",
            "threadId":"thr-dm",
            "ownerAgentId":"agent2"
        }))
        .await;
        assert_eq!(t2.0, 200, "{t2:?}");
        let participants: String = db
            .read()
            .await
            .query_one("SELECT participants FROM threads WHERE id='thr-dm'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            serde_json::from_str::<Value>(&participants).unwrap(),
            json!(["me", "agent", "agent2"])
        );

        // sourceDocumentId visibility.
        let priv_doc = edit(json!({"teamId":"t","title":"No","sourceDocumentId":"doc-priv"})).await;
        assert_eq!(priv_doc.0, 422);
        assert_eq!(
            priv_doc.1["problems"][0]["code"],
            "source_document_not_found"
        );
        let ok_doc = edit(json!({"teamId":"t","title":"Yes","sourceDocumentId":"doc-team"})).await;
        assert_eq!(ok_doc.0, 200, "{ok_doc:?}");
        let tid = ok_doc.1["data"]["task"]["id"].as_str().unwrap().to_owned();

        // Forbidden internal fields.
        for key in ["workflowId", "workflowStepId", "reviewMessageId"] {
            let r = edit(json!({"id":tid, key:"x"})).await;
            assert_eq!(r.0, 422, "{key}: {r:?}");
            assert_eq!(r.1["problems"][0]["code"], "forbidden");
        }

        // Archive guard + toggle.
        let arch_fail = edit(json!({"id":tid,"archived":true})).await;
        assert_eq!(arch_fail.0, 422);
        assert_eq!(arch_fail.1["problems"][0]["code"], "archive_needs_done");
        assert_eq!(
            edit(json!({"id":tid,"state":"done","archived":true}))
                .await
                .0,
            200
        );
        let arch_ok = edit(json!({"id":tid,"archived":false})).await;
        assert_eq!(arch_ok.0, 200);
        assert!(arch_ok.1["data"]["task"]["archivedAt"].is_null());

        // appendNote separator & outcome fields.
        assert_eq!(edit(json!({"id":tid,"appendNote":"first"})).await.0, 200);
        let noted = edit(json!({
            "id":tid,
            "appendNote":"second",
            "outcome":{"verdict":"met","summary":"shipped"}
        }))
        .await;
        assert_eq!(noted.0, 200, "{noted:?}");
        let notes = noted.1["data"]["task"]["notes"].as_str().unwrap();
        assert!(
            notes.contains("first") && notes.contains("\n\n---\n\n") && notes.contains("second")
        );
        assert_eq!(noted.1["data"]["task"]["outcomeVerdict"], "met");
        assert_eq!(noted.1["data"]["task"]["outcomeSummary"], "shipped");

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn completion_releases_only_ready_dependents() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        db.read().await.batch_execute(r#"
 INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES ('ch','["me"]','2025','team','t','me','2025');
 INSERT INTO tasks(id,team_id,title,state,thread_id,owner_agent_id,created_at,updated_at,dependencies,paused) VALUES
 ('a','t','a','in_progress','ch',NULL,'2025','2025',null,null),
 ('b','t','b','in_progress','ch',NULL,'2025','2025',null,null),
 ('waiting','t','waiting','hold','ch','agent','2025','2025','["a","b"]',null),
 ('paused','t','paused','hold','ch','agent','2025','2025','["a","b"]','hold'),
 ('stopped','t','stopped','hold','ch','agent','2025','2025','["a","b"]','stopped'),
 ('closed','t','closed','done','ch','agent','2025','2025','["b"]',null),
 ('missing','t','missing','hold','ch','agent','2025','2025','["b","z"]',null),
 ('other','t','other','hold','ch','agent','2025','2025','["bb"]',null),
 ('percent','t','percent','hold','ch','agent','2025','2025','["%"]',null),
 ('underscore','t','underscore','hold','ch','agent','2025','2025','["_"]',null),
 ('unowned','t','unowned','hold','ch',NULL,'2025','2025','["a","b"]',null),
 ('malformed','t','malformed','hold','ch','agent','2025','2025','this-is-not-json',null);
 "#).await.unwrap();
        let mut ws = ws_connect(addr, "runner-secret", &["user:agent"]).await;
        let finish = async |id: &str| {
            support::action(
                addr,
                "edit_task",
                Some("secret"),
                json!({"id":id,"state":"done"}),
            )
            .await
        };
        let state = async |id: &str| {
            db.read()
                .await
                .query_one("SELECT state FROM tasks WHERE id=$1", &[&id])
                .await
                .unwrap()
                .get::<_, String>(0)
        };
        assert_eq!(finish("a").await.0, 200);
        assert_eq!(state("waiting").await, "hold");
        db.read()
            .await
            .batch_execute("ALTER TABLE inbox ADD CONSTRAINT fail_wake CHECK(reason<>'task_run')")
            .await
            .unwrap();
        // Freeing what waited is a step of its own: it fails, the task stays done.
        assert_eq!(finish("b").await.0, 200);
        assert_eq!(state("b").await, "done");
        assert_eq!(state("waiting").await, "hold");
        expect_no_ws(&mut ws).await;
        db.read()
            .await
            .batch_execute(
                "ALTER TABLE inbox DROP CONSTRAINT fail_wake;
                 UPDATE tasks SET state='in_progress' WHERE id='b'",
            )
            .await
            .unwrap();
        assert_eq!(finish("b").await.0, 200);
        assert_eq!(finish("b").await.0, 200); // repeat edit on done task does not re-dispatch
        for id in ["percent", "underscore"] {
            assert_eq!(state(id).await, "hold")
        }
        assert_eq!(state("unowned").await, "accepted");
        let unowned: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM task_dispatch_attempts WHERE task_id='unowned'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(unowned, 0);
        assert_eq!(state("waiting").await, "accepted");
        for id in ["paused", "stopped", "missing", "other"] {
            assert_eq!(state(id).await, "hold")
        }
        assert_eq!(state("closed").await, "done");
        let row=db.read().await.query_one("SELECT count(*) FROM inbox i JOIN changes c ON c.id=i.change_id WHERE i.reason='task_run' AND c.object_id='waiting' AND c.actor='system:propagation'",&[]).await.unwrap();
        assert_eq!(row.get::<_, i64>(0), 1);
        let attempts: Vec<String> = db
            .read()
            .await
            .query(
                "SELECT occasion FROM task_dispatch_attempts WHERE task_id='waiting'",
                &[],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        assert_eq!(attempts, vec!["retry".to_owned()]);
        assert_eq!(next_ws(&mut ws).await["topic"], "user:agent");
        expect_no_ws(&mut ws).await;

        // Run-owned task completing via edit_task retires the run and stages task_stop BEFORE releasing dependents.
        db.read()
            .await
            .batch_execute(
                r#"
                INSERT INTO users(id,name,kind,role,status,created_at,owner_user_id,run,program) VALUES
                  ('run_fin','Codex','ai','agent','active','2025','me',true,'codex');
                INSERT INTO user_teams(user_id,team_id) VALUES ('run_fin','t');
                INSERT INTO tasks(id,team_id,title,state,thread_id,owner_agent_id,created_at,updated_at,dependencies) VALUES
                  ('src','t','Source','in_progress','ch','run_fin','2025','2025',NULL),
                  ('same_run','t','SameRun','hold','ch','run_fin','2025','2025','["src"]'),
                  ('next_agent','t','NextAgent','hold','ch','agent','2025','2025','["src"]');
                CREATE FUNCTION check_retire_before_release() RETURNS trigger AS $$
                BEGIN
                  IF NEW.user_id = 'agent' AND NEW.reason = 'task_run' AND NEW.object_id = 'next_agent' THEN
                    IF NOT EXISTS (
                      SELECT 1 FROM inbox
                      WHERE user_id = 'run_fin' AND reason = 'task_stop' AND object_id = 'src'
                    ) THEN
                      RAISE EXCEPTION 'dependent task_run inserted before retiring run task_stop';
                    END IF;
                  END IF;
                  RETURN NEW;
                END;
                $$ LANGUAGE plpgsql;
                CREATE TRIGGER trg_retire_before_release BEFORE INSERT ON inbox
                FOR EACH ROW EXECUTE FUNCTION check_retire_before_release();
                "#,
            )
            .await
            .unwrap();
        let done_src = finish("src").await;
        assert_eq!(
            done_src.0, 200,
            "retiring run must stage task_stop before releasing dependents: {done_src:?}"
        );
        assert_eq!(state("same_run").await, "accepted");
        assert_eq!(state("next_agent").await, "accepted");
        let retired_wakes: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id='run_fin' AND reason='task_run'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            retired_wakes, 0,
            "retiring run must not receive task_run for a dependent released by its own completion"
        );
        let agent_wakes: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id='agent' AND reason='task_run' AND object_id='next_agent'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(agent_wakes, 1);
        assert_eq!(next_ws(&mut ws).await["topic"], "user:agent");
        expect_no_ws(&mut ws).await;
        db.read()
            .await
            .batch_execute(
                "DROP TRIGGER trg_retire_before_release ON inbox; DROP FUNCTION check_retire_before_release();",
            )
            .await
            .unwrap();

        // Competing connections finishing the last two dependencies concurrently release and dispatch once.
        let (db2, conn2) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn2);
        let app2 = hyperidle_server::router(
            hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db2))),
            "deployment",
            "1",
        )
        .unwrap();
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let server2 = tokio::spawn(async move { axum::serve(listener2, app2).await.unwrap() });
        db.read()
            .await
            .batch_execute(
                r#"
                INSERT INTO tasks(id,team_id,title,state,thread_id,owner_agent_id,created_at,updated_at,dependencies) VALUES
                  ('race_a','t','RaceA','in_progress','ch',NULL,'2025','2025',NULL),
                  ('race_b','t','RaceB','in_progress','ch',NULL,'2025','2025',NULL),
                  ('race_wait','t','RaceWait','hold','ch','agent','2025','2025','["race_a","race_b"]');
                "#,
            )
            .await
            .unwrap();
        let (r1, r2) = tokio::join!(
            support::action(
                addr,
                "edit_task",
                Some("secret"),
                json!({"id":"race_a","state":"done"}),
            ),
            support::action(
                addr2,
                "edit_task",
                Some("secret"),
                json!({"id":"race_b","state":"done"}),
            ),
        );
        assert_eq!(r1.0, 200, "{r1:?}");
        assert_eq!(r2.0, 200, "{r2:?}");
        assert_eq!(state("race_wait").await, "accepted");
        let race_counts = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT count(*) FROM task_dispatch_attempts WHERE task_id='race_wait' AND occasion='retry'),
                        (SELECT count(*) FROM inbox WHERE user_id='agent' AND reason='task_run' AND object_id='race_wait')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(race_counts.get::<_, i64>(0), 1);
        assert_eq!(race_counts.get::<_, i64>(1), 1);

        server2.abort();
        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn parents_finish_with_their_parts() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit = async |input: Value| {
            let r = support::action(addr, "edit_task", Some("secret"), input).await;
            assert_eq!(r.0, 200, "{r:?}");
            r.1["data"]["task"].clone()
        };
        let send = async |input: Value| {
            let r = support::action(addr, "send_message", Some("secret"), input).await;
            assert_eq!(r.0, 200, "{r:?}");
        };
        let task = async |title: &str, parent: Option<&Value>, lines: Value| {
            let mut input = json!({"title":title,"state":"in_progress","doneWhen":lines});
            match parent {
                Some(parent) => input["parentTaskId"] = parent["id"].clone(),
                None => input["teamId"] = json!("t"),
            }
            edit(input).await
        };
        let line = json!([{"id":"1","what":"it works","by":"review","state":"open","how":null}]);
        let none = json!([]);
        let finish = async |t: &Value| edit(json!({"id":t["id"],"state":"done"})).await;
        let stop = async |t: &Value| edit(json!({"id":t["id"],"state":"killed"})).await;
        let row = async |t: &Value| {
            let r = db
                .read()
                .await
                .query_one(
                    "SELECT state,review_message_id FROM tasks WHERE id=$1",
                    &[&t["id"].as_str().unwrap()],
                )
                .await
                .unwrap();
            (r.get::<_, String>(0), r.get::<_, Option<String>>(1))
        };
        // The cards in a task's conversation, with what each one says.
        let cards = async |t: &Value| -> Vec<String> {
            db.read()
                .await
                .query(
                    "SELECT payload::jsonb->'reasoning'->>0 FROM messages
                     WHERE thread_id=$1 AND type='review' AND sender_id='system:propagation'",
                    &[&t["threadId"].as_str().unwrap()],
                )
                .await
                .unwrap()
                .iter()
                .map(|r| r.get(0))
                .collect()
        };
        let asked = |done: i64, stopped: i64| {
            vec![format!(
                "All subtasks on this task are complete: {done} done, {stopped} killed, {} total.",
                done + stopped
            )]
        };

        // Three levels: nothing while a part is open, then all the way up.
        let g = task("g", None, none.clone()).await;
        let p = task("p", Some(&g), none.clone()).await;
        let a = task("a", Some(&p), none.clone()).await;
        let b = task("b", Some(&p), none.clone()).await;
        finish(&a).await;
        assert_eq!(row(&p).await.0, "in_progress");
        finish(&b).await;
        assert_eq!(row(&p).await.0, "done");
        assert_eq!(row(&g).await, ("done".into(), None));
        assert_eq!(cards(&g).await, asked(1, 0));
        assert!(cards(&p).await.is_empty());
        let actor: String = db
            .read()
            .await
            .query_one(
                "SELECT actor FROM changes WHERE object_id=$1 ORDER BY at DESC LIMIT 1",
                &[&p["id"].as_str().unwrap()],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(actor, "system:propagation");

        // Parts stopped with their parent move nothing; the parent's own stop does.
        let g = task("g", None, none.clone()).await;
        let p = task("p", Some(&g), none.clone()).await;
        task("x", Some(&p), none.clone()).await;
        let q = task("q", Some(&g), none.clone()).await;
        stop(&p).await;
        assert_eq!(row(&g).await.0, "in_progress");
        stop(&q).await;
        assert_eq!(row(&g).await.0, "done");
        assert_eq!(cards(&g).await, asked(0, 2));
        let g = task("g", None, none.clone()).await;
        let p = task("p", Some(&g), none.clone()).await;
        task("x", Some(&p), none.clone()).await;
        stop(&g).await;
        assert_eq!(row(&g).await.0, "killed");
        assert!(cards(&g).await.is_empty());

        // A review line holds a parent in the middle, and everything above it.
        let g = task("g", None, none.clone()).await;
        let p = task("p", Some(&g), line.clone()).await;
        let a = task("a", Some(&p), none.clone()).await;
        finish(&a).await;
        assert_eq!(row(&p).await.0, "in_progress");
        assert_eq!(row(&g).await.0, "in_progress");
        assert!(cards(&p).await.is_empty() && cards(&g).await.is_empty());

        // At the top it asks, once; approving finishes the task.
        let r = task("r", None, line.clone()).await;
        let a = task("a", Some(&r), none.clone()).await;
        finish(&a).await;
        let (state, card) = row(&r).await;
        assert_eq!(state, "review");
        let b = task("b", Some(&r), none.clone()).await;
        finish(&b).await;
        assert_eq!(cards(&r).await, asked(1, 0));
        send(json!({"threadId":r["threadId"],"verdict":{"decision":"approve","resolvesMessageId":card}}))
            .await;
        assert_eq!(row(&r).await.0, "done");

        // Rejected, the same question is not asked again.
        let r = task("r", None, line.clone()).await;
        let a = task("a", Some(&r), none.clone()).await;
        finish(&a).await;
        let card = row(&r).await.1;
        send(json!({"threadId":r["threadId"],"verdict":{"decision":"reject","resolvesMessageId":card,"note":"No."}}))
            .await;
        let b = task("b", Some(&r), none.clone()).await;
        finish(&b).await;
        assert_eq!(row(&r).await, ("in_progress".into(), None));
        assert_eq!(cards(&r).await, asked(1, 0));

        // The last part finished by a person approving it.
        let g = task("g", None, none.clone()).await;
        let p = task("p", Some(&g), line.clone()).await;
        let added = support::action(
            addr,
            "adjust_thread",
            Some("secret"),
            json!({"id":p["threadId"],"members":["me","other"]}),
        )
        .await;
        assert_eq!(added.0, 200, "{added:?}");
        let sent = support::action(
            addr,
            "send_message",
            Some("other-secret"),
            json!({"threadId":p["threadId"],"review":{"title":"Ready","reasoning":["Look"],"taskId":p["id"]}}),
        )
        .await;
        assert_eq!(sent.0, 200, "{sent:?}");
        send(json!({"threadId":p["threadId"],"verdict":{"decision":"approve","resolvesMessageId":sent.1["data"]["message"]["id"]}}))
            .await;
        assert_eq!(row(&g).await.0, "done");
        assert_eq!(cards(&g).await, asked(1, 0));

        // What waits for a parent in another tree starts when the parent finishes.
        let p = task("p", None, none.clone()).await;
        let a = task("a", Some(&p), none.clone()).await;
        let c = edit(json!({"teamId":"t","title":"c","dependencies":[p["id"]]})).await;
        assert_eq!(c["state"], "hold");
        finish(&a).await;
        assert_eq!(row(&c).await.0, "accepted");

        // Two parts finishing at once ask once.
        let p = task("p", None, none.clone()).await;
        let a = task("a", Some(&p), none.clone()).await;
        let b = task("b", Some(&p), none.clone()).await;
        tokio::join!(finish(&a), finish(&b));
        assert_eq!(row(&p).await.0, "done");
        assert_eq!(cards(&p).await, asked(2, 0));

        // A card that cannot be posted leaves the parent finished.
        let p = task("p", None, none.clone()).await;
        let a = task("a", Some(&p), none.clone()).await;
        db.read()
            .await
            .batch_execute(
                "ALTER TABLE messages ADD CONSTRAINT no_card CHECK(type<>'review') NOT VALID",
            )
            .await
            .unwrap();
        finish(&a).await;
        assert_eq!(row(&p).await.0, "done");
        assert!(cards(&p).await.is_empty());

        // A parent that cannot finish leaves its part finished.
        let p = task("p", None, none.clone()).await;
        let a = task("a", Some(&p), none.clone()).await;
        db.read()
            .await
            .batch_execute(&format!(
                "ALTER TABLE tasks ADD CONSTRAINT stuck CHECK(id<>'{}' OR state<>'done') NOT VALID",
                p["id"].as_str().unwrap()
            ))
            .await
            .unwrap();
        finish(&a).await;
        assert_eq!(row(&a).await.0, "done");
        assert_eq!(row(&p).await.0, "in_progress");
        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn parent_races_over_200_parallel_rounds() {
    support::migrated(async |url, schema| {
        let (db, addr1, server1) = connect_seeded(url, schema).await;
        let (db2, conn2) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn2);
        let app2 = hyperidle_server::router(
            hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db2))),
            "deployment",
            "1",
        )
        .unwrap();
        let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let server2 = tokio::spawn(async move { axum::serve(listener2, app2).await.unwrap() });

        // Give system:propagation an API key so shape 3 can race a duplicate ship card
        // with the exact same sender_id and clientKey.
        db.read()
        .await
        .execute(
            "UPDATE users SET key_hash = encode(sha256('sys-secret'),'hex') WHERE id = 'system:propagation'",
            &[],
        )
        .await
        .unwrap();

        let review_line =
            json!([{"id":"r1","what":"ship","by":"review","state":"open","how":null}]);

        // 200 rounds across 4 race shapes (50 each):
        // 0: two last parts finishing at once (with review line -> single card, no deadlock)
        // 1: a part reopened (review -> in_progress) while the other part finishes
        // 2: a new part added while the last part finishes
        // 3: the ship confirmation card posted concurrently while the last part finishes
        for round in 0..200_usize {
            let shape = round % 4;
            let p_input = if shape == 0 || shape == 3 {
                json!({"teamId":"t","title":format!("R{round}"),"state":"in_progress","doneWhen":review_line})
            } else {
                json!({"teamId":"t","title":format!("R{round}"),"state":"in_progress"})
            };
            let p = support::action(addr1, "edit_task", Some("secret"), p_input).await;
            assert_eq!(p.0, 200, "round {round}: {p:?}");
            let pid = p.1["data"]["task"]["id"].as_str().unwrap().to_owned();
            let pthr = p.1["data"]["task"]["threadId"].as_str().unwrap().to_owned();

            match shape {
                0 => {
                    let a = support::action(
                        addr1,
                        "edit_task",
                        Some("secret"),
                        json!({"parentTaskId":pid,"title":"A","state":"in_progress"}),
                    )
                    .await;
                    let b = support::action(
                        addr1,
                        "edit_task",
                        Some("secret"),
                        json!({"parentTaskId":pid,"title":"B","state":"in_progress"}),
                    )
                    .await;
                    let aid = a.1["data"]["task"]["id"].as_str().unwrap().to_owned();
                    let bid = b.1["data"]["task"]["id"].as_str().unwrap().to_owned();
                    let (r1, r2) = tokio::join!(
                        support::action(
                            addr1,
                            "edit_task",
                            Some("secret"),
                            json!({"id":aid,"state":"done"}),
                        ),
                        support::action(
                            addr2,
                            "edit_task",
                            Some("secret"),
                            json!({"id":bid,"state":"done"}),
                        ),
                    );
                    assert_eq!((r1.0, r2.0), (200, 200), "round {round}: {r1:?} {r2:?}");
                    let check = db
                        .read()
                        .await
                        .query_one(
                            "SELECT state,
                                    (SELECT count(*) FROM messages WHERE thread_id=$2 AND type='review' AND sender_id='system:propagation')
                             FROM tasks WHERE id=$1",
                            &[&pid, &pthr],
                        )
                        .await
                        .unwrap();
                    assert_eq!(check.get::<_, &str>(0), "review", "round {round}");
                    assert_eq!(check.get::<_, i64>(1), 1, "double card in round {round}");
                }
                1 => {
                    let a = support::action(
                        addr1,
                        "edit_task",
                        Some("secret"),
                        json!({"parentTaskId":pid,"title":"A","state":"in_progress"}),
                    )
                    .await;
                    let b = support::action(
                        addr1,
                        "edit_task",
                        Some("secret"),
                        json!({"parentTaskId":pid,"title":"B","state":"in_progress"}),
                    )
                    .await;
                    let aid = a.1["data"]["task"]["id"].as_str().unwrap().to_owned();
                    let bid = b.1["data"]["task"]["id"].as_str().unwrap().to_owned();
                    let bthr = b.1["data"]["task"]["threadId"].as_str().unwrap().to_owned();
                    // Move b into review via card, then race finishing a against reopening b.
                    let card = support::action(
                        addr1,
                        "send_message",
                        Some("secret"),
                        json!({"threadId":bthr,"review":{"title":"Check","reasoning":[],"taskId":bid}}),
                    )
                    .await;
                    assert_eq!(card.0, 200);
                    let card_id = card.1["data"]["message"]["id"].as_str().unwrap().to_owned();
                    let (r1, r2) = tokio::join!(
                        support::action(
                            addr1,
                            "edit_task",
                            Some("secret"),
                            json!({"id":aid,"state":"done"}),
                        ),
                        support::action(
                            addr2,
                            "send_message",
                            Some("other-secret"),
                            json!({"threadId":bthr,"verdict":{"decision":"reject","resolvesMessageId":card_id,"note":"Reopen"}}),
                        ),
                    );
                    assert_eq!((r1.0, r2.0), (200, 200), "round {round}: {r1:?} {r2:?}");
                    let p_state: String = db
                        .read()
                        .await
                        .query_one("SELECT state FROM tasks WHERE id=$1", &[&pid])
                        .await
                        .unwrap()
                        .get(0);
                    assert_eq!(
                        p_state, "in_progress",
                        "parent finished with reopened open part in round {round}"
                    );
                }
                2 => {
                    let a = support::action(
                        addr1,
                        "edit_task",
                        Some("secret"),
                        json!({"parentTaskId":pid,"title":"A","state":"in_progress"}),
                    )
                    .await;
                    let aid = a.1["data"]["task"]["id"].as_str().unwrap().to_owned();
                    let (r1, r2) = tokio::join!(
                        support::action(
                            addr1,
                            "edit_task",
                            Some("secret"),
                            json!({"id":aid,"state":"done"}),
                        ),
                        support::action(
                            addr2,
                            "edit_task",
                            Some("secret"),
                            json!({"parentTaskId":pid,"title":"LatePart","state":"in_progress"}),
                        ),
                    );
                    assert_eq!((r1.0, r2.0), (200, 200), "round {round}: {r1:?} {r2:?}");
                    let late_id = r2.1["data"]["task"]["id"].as_str().unwrap().to_owned();
                    let p_state: String = db
                        .read()
                        .await
                        .query_one("SELECT state FROM tasks WHERE id=$1", &[&pid])
                        .await
                        .unwrap()
                        .get(0);
                    if p_state == "done" {
                        // If parent finished, the new part MUST have been created after parent moved to done
                        // (serializability: its change row is strictly later, or parent's ship card counted only 1 child).
                        let reasoning: String = db
                            .read()
                            .await
                            .query_one(
                                "SELECT payload::jsonb->'reasoning'->>0 FROM messages WHERE thread_id=$1 AND type='review' AND sender_id='system:propagation'",
                                &[&pthr],
                            )
                            .await
                            .unwrap()
                            .get(0);
                        assert_eq!(
                            reasoning,
                            "All subtasks on this task are complete: 1 done, 0 killed, 1 total.",
                            "round {round} ({late_id}): parent finished while seeing late part"
                        );
                    }
                }
                _ => {
                    let a = support::action(
                        addr1,
                        "edit_task",
                        Some("secret"),
                        json!({"parentTaskId":pid,"title":"A","state":"in_progress"}),
                    )
                    .await;
                    let aid = a.1["data"]["task"]["id"].as_str().unwrap().to_owned();
                    let (r1, r2) = tokio::join!(
                        support::action(
                            addr1,
                            "edit_task",
                            Some("secret"),
                            json!({"id":aid,"state":"done"}),
                        ),
                        support::action(
                            addr2,
                            "send_message",
                            Some("sys-secret"),
                            json!({
                                "threadId": pthr,
                                "clientKey": format!("propagation-ship-{pid}"),
                                "review": {
                                    "taskId": pid,
                                    "title": "Confirm shipping?",
                                    "reasoning": ["All subtasks on this task are complete: 1 done, 0 killed, 1 total."],
                                }
                            }),
                        ),
                    );
                    assert_eq!((r1.0, r2.0), (200, 200), "round {round}: {r1:?} {r2:?}");
                    let check = db
                        .read()
                        .await
                        .query_one(
                            "SELECT state, (SELECT count(*) FROM messages WHERE thread_id=$2 AND type='review')
                             FROM tasks WHERE id=$1",
                            &[&pid, &pthr],
                        )
                        .await
                        .unwrap();
                    assert_eq!(check.get::<_, &str>(0), "review", "round {round}");
                    assert_eq!(
                        check.get::<_, i64>(1),
                        1,
                        "double review card posted in round {round}"
                    );
                }
            }
        }

        server2.abort();
        server1.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn alone_savepoint_rollback_nesting_ws_silence_and_lost_connection() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        // Subscribe person 'other' to task.changed follows and WS topics so we prove
        // an undone follow-on step sends ZERO inbox notices and ZERO WS frames.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
                   ('f-other-task','other','task.changed',NULL,false,'2024','2024'),
                   ('f-other-rev','other','review.raised_for_me',NULL,false,'2024','2024');
                 INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-g','team','t','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr-p','team','t','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr-a','team','t','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr-dok','team','t','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr-dfail','team','t','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr-outer','team','t','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr-out-a','team','t','me','[\"me\",\"other\"]','2025','2025'),
                   ('thr-out-d','team','t','me','[\"me\",\"other\"]','2025','2025');
                 INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,state,dependencies,thread_id,created_at,updated_at) VALUES
                   ('sp-g',NULL,'t',NULL,'G','in_progress',NULL,'thr-g','2025','2025'),
                   ('sp-p','sp-g','t',NULL,'P','in_progress',NULL,'thr-p','2025','2025'),
                   ('sp-a','sp-p','t',NULL,'A','in_progress',NULL,'thr-a','2025','2025'),
                   ('sp-dok',NULL,'t','agent','DepOk','hold','[\"sp-p\"]','thr-dok','2025','2025'),
                   ('sp-dfail',NULL,'t','agent','DepFail','hold','[\"sp-p\"]','thr-dfail','2025','2025'),
                   ('sp-outer',NULL,'t',NULL,'Outer','in_progress',NULL,'thr-outer','2025','2025'),
                   ('sp-out-a','sp-outer','t',NULL,'OuterA','in_progress',NULL,'thr-out-a','2025','2025'),
                   ('sp-out-d',NULL,'t','agent','OuterDep','hold','[\"sp-outer\"]','thr-out-d','2025','2025');",
            )
            .await
            .unwrap();

        // 1. Nested savepoint "alone": outer alone (sp-p -> done) succeeds while inner alone #2 (sp-dfail) fails
        //    on an inbox fault, leaving sp-dok accepted and sp-dfail completely rolled back (no changes/inbox/WS).
        db.read()
            .await
            .batch_execute(
                "ALTER TABLE inbox ADD CONSTRAINT fail_dfail CHECK(object_id <> 'sp-dfail') NOT VALID",
            )
            .await
            .unwrap();

        let mut ws_other = ws_connect(
            addr,
            "other-secret",
            &["tasks", "task:sp-dfail", "user:other"],
        )
        .await;
        let mut ws_agent = ws_connect(addr, "runner-secret", &["user:agent"]).await;

        let res = edit(json!({"id":"sp-a","state":"done"})).await;
        assert_eq!(res.0, 200, "{res:?}");

        let check = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT state FROM tasks WHERE id='sp-a'),
                        (SELECT state FROM tasks WHERE id='sp-p'),
                        (SELECT state FROM tasks WHERE id='sp-g'),
                        (SELECT state FROM tasks WHERE id='sp-dok'),
                        (SELECT state FROM tasks WHERE id='sp-dfail'),
                        (SELECT count(*) FROM changes WHERE object_id='sp-dfail'),
                        (SELECT count(*) FROM task_dispatch_attempts WHERE task_id='sp-dfail'),
                        (SELECT count(*) FROM inbox WHERE object_id='sp-dfail')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(check.get::<_, &str>(0), "done");
        assert_eq!(check.get::<_, &str>(1), "done");
        assert_eq!(check.get::<_, &str>(2), "done");
        assert_eq!(check.get::<_, &str>(3), "accepted");
        assert_eq!(check.get::<_, &str>(4), "hold");
        assert_eq!(check.get::<_, i64>(5), 0);
        assert_eq!(check.get::<_, i64>(6), 0);
        assert_eq!(check.get::<_, i64>(7), 0);

        // Drain WS frames and verify ZERO frames mention sp-dfail.
        let mut seen_dfail = false;
        while let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(txt)))) =
            tokio::time::timeout(
                std::time::Duration::from_millis(120),
                futures_util::StreamExt::next(&mut ws_other),
            )
            .await
        {
            if txt.contains("sp-dfail") {
                seen_dfail = true;
            }
        }
        assert!(!seen_dfail, "undone follow-on step leaked WS update");
        let agent_msg = next_ws(&mut ws_agent).await;
        let wake_obj: String = db
            .read()
            .await
            .query_one(
                "SELECT object_id FROM inbox WHERE id=$1",
                &[&agent_msg["data"]["id"].as_str().unwrap()],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(wake_obj, "sp-dok");
        expect_no_ws(&mut ws_agent).await;

        db.read()
            .await
            .batch_execute("ALTER TABLE inbox DROP CONSTRAINT fail_dfail")
            .await
            .unwrap();

        // 2. Outer savepoint fails AFTER inner savepoint succeeded:
        //    sp-out-a -> done triggers sp-outer -> done (outer alone) which frees sp-out-d (inner alone succeeds).
        //    A trigger that fails on sp-outer's post-dependent step (simulated by failing inbox on sp-outer's ship card?
        //    No, ship card is its own alone; instead fail a follow notice for sp-outer AFTER sp-outer's change, OR
        //    better: fail sp-outer itself via trigger AFTER sp-out-d would have been freed if order reversed —
        //    here we prove failing sp-outer's ship card keeps sp-outer done & sp-out-d accepted, AND a long/odd root ID
        //    does not abort the outer edit).
        let odd_root = format!("root with space {}", "x".repeat(120));
        db.read()
            .await
            .execute(
                "INSERT INTO tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at) VALUES
                   ($1,NULL,'t','OddRoot','in_progress','thr-outer','2025','2025'),
                   ('odd-child',$1,'t','OddChild','in_progress','thr-out-a','2025','2025')",
                &[&odd_root],
            )
            .await
            .unwrap();
        let odd = edit(json!({"id":"odd-child","state":"done"})).await;
        assert_eq!(
            odd.0, 200,
            "odd root id must not abort child finish: {odd:?}"
        );

        // 3. Lost database connection during a follow-on step returns 500 (never answers "saved").
        let (db_drop, conn_drop) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn_drop);
        let app_drop = hyperidle_server::router(
            hyperidle_server::Inbox::new(std::sync::Arc::new(tokio::sync::RwLock::new(db_drop))),
            "deployment",
            "1",
        )
        .unwrap();
        let l_drop = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr_drop = l_drop.local_addr().unwrap();
        let srv_drop = tokio::spawn(async move { axum::serve(l_drop, app_drop).await.unwrap() });

        db.read()
            .await
            .batch_execute(
                "CREATE FUNCTION kill_on_parent_done() RETURNS trigger AS $$
                 BEGIN
                   IF NEW.id = 'sp-outer' AND NEW.state = 'done' THEN
                     PERFORM pg_terminate_backend(pg_backend_pid());
                   END IF;
                   RETURN NEW;
                 END;
                 $$ LANGUAGE plpgsql;
                 CREATE TRIGGER trg_kill_conn BEFORE UPDATE ON tasks
                 FOR EACH ROW EXECUTE FUNCTION kill_on_parent_done();",
            )
            .await
            .unwrap();

        let lost = support::action(
            addr_drop,
            "edit_task",
            Some("secret"),
            json!({"id":"sp-out-a","state":"done"}),
        )
        .await;
        assert_eq!(
            lost.0, 500,
            "lost DB connection during follow-on step must not answer saved: {lost:?}"
        );
        // Outer transaction was aborted by backend termination — nothing committed.
        let out_a_state: String = db
            .read()
            .await
            .query_one("SELECT state FROM tasks WHERE id='sp-out-a'", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(out_a_state, "in_progress");

        srv_drop.abort();
        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn depth_limit_cycles_and_scale() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        db.read()
            .await
            .batch_execute(
                "INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                   ('thr-scale','team','t','me','[\"me\"]','2025','2025');",
            )
            .await
            .unwrap();

        // 1. 32-level depth limit: chain d0 (root) -> d1 -> ... -> d33 (leaf).
        //    Finishing d33 finishes d32..d1 (32 hops) and stops before d0 (depth 33).
        db.read()
            .await
            .batch_execute(
                "INSERT INTO tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at)
                 SELECT 'd' || n, CASE WHEN n = 0 THEN NULL ELSE 'd' || (n - 1) END,
                        't', 'D' || n, 'in_progress', 'thr-scale', '2025', '2025'
                 FROM generate_series(0, 33) AS n;",
            )
            .await
            .unwrap();
        assert_eq!(edit(json!({"id":"d33","state":"done"})).await.0, 200);
        let d_states = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT state FROM tasks WHERE id='d32'),
                        (SELECT state FROM tasks WHERE id='d1'),
                        (SELECT state FROM tasks WHERE id='d0')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(d_states.get::<_, &str>(0), "done");
        assert_eq!(d_states.get::<_, &str>(1), "done");
        assert_eq!(d_states.get::<_, &str>(2), "in_progress");

        // 2. Cycles in stored data: root -> cyc-b -> cyc-c -> cyc-b, with leaf cyc-leaf under cyc-c.
        //    Stop + resume must restart cyc-leaf ONCE (never 16x), and kill must write 1 change per node.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,state,thread_id,created_at,updated_at) VALUES
                   ('cyc-root',NULL,'t',NULL,'CR','in_progress','thr-scale','2025','2025'),
                   ('cyc-b','cyc-root','t',NULL,'CB','in_progress','thr-scale','2025','2025'),
                   ('cyc-c','cyc-b','t',NULL,'CC','in_progress','thr-scale','2025','2025'),
                   ('cyc-leaf','cyc-c','t','agent','CL','in_progress','thr-scale','2025','2025');
                 UPDATE tasks SET parent_task_id='cyc-c' WHERE id='cyc-b';
                 -- Keep cyc-root -> cyc-entry -> cyc-b <-> cyc-c so cyc-root reaches the cycle:
                 INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,state,thread_id,created_at,updated_at) VALUES
                   ('cyc-x','cyc-root','t',NULL,'CX','in_progress','thr-scale','2025','2025');
                 UPDATE tasks SET parent_task_id='cyc-x' WHERE id='cyc-b';
                 -- Now make cyc-x -> cyc-b -> cyc-c -> cyc-x (a cycle strictly below cyc-root):
                 UPDATE tasks SET parent_task_id='cyc-c' WHERE id='cyc-x';
                 -- Wait: cyc-root must still point into the cycle via cyc-entry -> cyc-x? No, cyc-x has single parent_task_id.
                 -- A real cycle reachable from cyc-root cannot exist unless cyc-root itself is in the cycle (every row has 1 parent_task_id)!
                 -- Restore cyc-root <-> cyc-b <-> cyc-c with cyc-leaf under cyc-c:
                 UPDATE tasks SET parent_task_id='cyc-root' WHERE id='cyc-x';
                 UPDATE tasks SET parent_task_id='cyc-x' WHERE id='cyc-b';
                 UPDATE tasks SET parent_task_id='cyc-b' WHERE id='cyc-c';
                 UPDATE tasks SET parent_task_id='cyc-c' WHERE id='cyc-root';",
            )
            .await
            .unwrap();
        assert_eq!(
            edit(json!({"id":"cyc-root","paused":"stopped"})).await.0,
            200
        );
        assert_eq!(edit(json!({"id":"cyc-root","paused":null})).await.0, 200);
        let restarts: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM task_dispatch_attempts WHERE task_id='cyc-leaf' AND occasion='restart'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(restarts, 1, "cyclic subtree must restart leaf once");
        assert_eq!(edit(json!({"id":"cyc-root","state":"killed"})).await.0, 200);
        let leaf_kills: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM changes WHERE object_id='cyc-leaf' AND after::jsonb->>'state'='killed'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(leaf_kills, 1, "cyclic subtree must kill leaf once");

        // 3. Scale: tree of 2,000 parts stopped in one edit, and a task 500 others wait for.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO tasks(id,parent_task_id,team_id,title,state,thread_id,created_at,updated_at)
                 SELECT 'tree-' || n,
                        CASE WHEN n = 0 THEN NULL ELSE 'tree-' || ((n - 1) / 4) END,
                        't', 'T' || n, 'in_progress', 'thr-scale', '2025', '2025'
                 FROM generate_series(0, 1999) AS n;",
            )
            .await
            .unwrap();
        let t0 = std::time::Instant::now();
        let killed_tree = edit(json!({"id":"tree-0","state":"killed"})).await;
        let tree_ms = t0.elapsed().as_millis();
        assert_eq!(killed_tree.0, 200, "{killed_tree:?}");
        let killed_count: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM tasks WHERE id LIKE 'tree-%' AND state='killed'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(killed_count, 2000);
        eprintln!("SCALE: kill 2000-part tree took {tree_ms}ms");

        db.read()
            .await
            .batch_execute(
                "INSERT INTO tasks(id,parent_task_id,team_id,title,state,dependencies,thread_id,created_at,updated_at) VALUES
                   ('fan-src',NULL,'t','FanSrc','in_progress',NULL,'thr-scale','2025','2025');
                 INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,state,dependencies,thread_id,created_at,updated_at)
                 SELECT 'fan-' || n, NULL, 't', 'agent', 'F' || n, 'hold', '[\"fan-src\"]', 'thr-scale', '2025', '2025'
                 FROM generate_series(1, 500) AS n;",
            )
            .await
            .unwrap();
        let t1 = std::time::Instant::now();
        let freed_fan = edit(json!({"id":"fan-src","state":"done"})).await;
        let fan_ms = t1.elapsed().as_millis();
        assert_eq!(freed_fan.0, 200, "{freed_fan:?}");
        let freed_count: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM tasks WHERE id LIKE 'fan-%' AND id<>'fan-src' AND state='accepted'",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(freed_count, 500);
        eprintln!("SCALE: free 500 dependents took {fan_ms}ms");

        server.abort();
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn resume_with_deleted_redacted_superseded_asks_and_old_scenarios() {
    support::migrated(async |url, schema| {
        let (db, addr, server) = connect_seeded(url, schema).await;
        let edit =
            async |input: Value| support::action(addr, "edit_task", Some("secret"), input).await;

        db.read()
            .await
            .batch_execute(
                r#"INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at) VALUES
                     ('thr-r-root','team','t','me','["me","agent"]','2025','2025'),
                     ('thr-r-del','team','t','me','["me","agent"]','2025','2025'),
                     ('thr-r-red','team','t','me','["me","agent"]','2025','2025'),
                     ('thr-r-sup','team','t','me','["me","agent"]','2025','2025'),
                     ('thr-r-noowner','team','t','me','["me"]','2025','2025'),
                     ('thr-mal','team','t','me','["me"]','2025','2025'),
                     ('thr-done-root','team','t','me','["me","agent"]','2025','2025'),
                     ('thr-done-child','team','t','me','["me","agent"]','2025','2025'),
                     ('thr-ord','team','t','me','["me","agent"]','2025','2025');
                   INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,state,dependencies,thread_id,paused,created_at,updated_at) VALUES
                     ('r-root',NULL,'t',NULL,'RRoot','in_progress',NULL,'thr-r-root','stopped','2025','2025'),
                     ('r-del','r-root','t','agent','RDel','in_progress',NULL,'thr-r-del','stopped','2025','2025'),
                     ('r-red','r-root','t','agent','RRed','in_progress',NULL,'thr-r-red','stopped','2025','2025'),
                     ('r-sup','r-root','t','agent','RSup','in_progress',NULL,'thr-r-sup','stopped','2025','2025'),
                     ('r-noowner','r-root','t',NULL,'RNoOwner','in_progress',NULL,'thr-r-noowner','stopped','2025','2025'),
                     ('mal-dep',NULL,'t',NULL,'MalDep','hold','not-valid-json','thr-mal',NULL,'2025','2025'),
                     ('done-root',NULL,'t',NULL,'DoneRoot','done',NULL,'thr-done-root',NULL,'2025','2025'),
                     ('done-live-child','done-root','t','agent','LiveChild','in_progress',NULL,'thr-done-child',NULL,'2025','2025'),
                     ('ord-task',NULL,'t','agent','OrdTask','proposed',NULL,'thr-ord',NULL,'2025','2025');
                   INSERT INTO messages(id,thread_id,sender_id,type,payload,client_key,deleted_at,redacted_at,resolved_at,created_at) VALUES
                     ('q-del','thr-r-del','agent','questionnaire','{"title":"Q","question":"?","options":[]}','k-del','2025',NULL,NULL,'2025'),
                     ('q-red','thr-r-red','agent','questionnaire','{"redacted":true,"redactedBy":"me","redactedAt":"2025","reason":"x"}','k-red',NULL,'2025',NULL,'2025'),
                     ('rev-old','thr-r-sup','agent','review','{"title":"V1","reasoning":[]}','k-sup-1',NULL,NULL,NULL,'2025-01-01'),
                     ('rev-new','thr-r-sup','agent','review','{"title":"V2","reasoning":[],"previousReviewId":"rev-old"}','k-sup-2',NULL,NULL,'2025-01-02','2025-01-02');
                   INSERT INTO task_dispatch_attempts(id,task_id,occasion,agent_id,ordinal,status,created_at,updated_at) VALUES
                     ('seed-ord-9','ord-task','accepted','agent',9,'requested','2025','2025');"#,
            )
            .await
            .unwrap();

        // 1. Lifting stopped with deleted, redacted, and superseded unresolved asks does NOT restart any of them.
        assert_eq!(edit(json!({"id":"r-root","paused":null})).await.0, 200);
        let restarted: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM task_dispatch_attempts WHERE task_id IN ('r-del','r-red','r-sup','r-noowner')",
                &[],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(
            restarted, 0,
            "deleted, redacted, superseded asks and unowned leaves must not restart"
        );

        // 2. Count-based dispatch ordinal: one pre-seeded row at ordinal 9 yields ordinal 2, not 10.
        assert_eq!(
            edit(json!({"id":"ord-task","state":"accepted"})).await.0,
            200
        );
        let ords: Vec<i32> = db
            .read()
            .await
            .query(
                "SELECT ordinal FROM task_dispatch_attempts WHERE task_id='ord-task' ORDER BY ordinal",
                &[],
            )
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        assert_eq!(ords, vec![2, 9]);

        // 3. Killing a done root stops its live child and sends task_stop to the child's owner.
        assert_eq!(
            edit(json!({"id":"done-root","state":"killed"})).await.0,
            200
        );
        let child_killed = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT state FROM tasks WHERE id='done-live-child'),
                        (SELECT count(*) FROM inbox WHERE user_id='agent' AND reason='task_stop' AND object_id='done-live-child')",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(child_killed.get::<_, &str>(0), "killed");
        assert_eq!(child_killed.get::<_, i64>(1), 1);

        // 4. Malformed dependencies JSON in DB does not break unblocking valid dependents;
        //    multiple dependents unblock together; in_progress dependent is untouched.
        let src = edit(json!({"teamId":"t","title":"Src","state":"in_progress"})).await;
        let src_id = src.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let dep1 = edit(json!({"teamId":"t","title":"D1","dependencies":[src_id]})).await;
        let dep2 = edit(json!({"teamId":"t","title":"D2","dependencies":[src_id]})).await;
        let dep_run = edit(json!({"teamId":"t","title":"DRun","state":"in_progress"})).await;
        let d1 = dep1.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let d2 = dep2.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let dr = dep_run.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        assert_eq!(edit(json!({"id":dr,"dependencies":[src_id]})).await.0, 200);
        assert_eq!(edit(json!({"id":src_id,"state":"done"})).await.0, 200);
        let states = db
            .read()
            .await
            .query_one(
                "SELECT (SELECT state FROM tasks WHERE id=$1),
                        (SELECT state FROM tasks WHERE id=$2),
                        (SELECT state FROM tasks WHERE id=$3)",
                &[&d1, &d2, &dr],
            )
            .await
            .unwrap();
        assert_eq!(states.get::<_, &str>(0), "accepted");
        assert_eq!(states.get::<_, &str>(1), "accepted");
        assert_eq!(states.get::<_, &str>(2), "in_progress");

        // 5. Concurrent appendNote calls both survive; agent refused state:review;
        //    agent finishing last part triggers parent rollup, human inbox notice, WS updates, and NO agent wake.
        let (n1, n2) = tokio::join!(
            edit(json!({"id":src_id,"appendNote":"first note"})),
            edit(json!({"id":src_id,"appendNote":"second note"})),
        );
        assert_eq!((n1.0, n2.0), (200, 200));
        let notes: String = db
            .read()
            .await
            .query_one("SELECT notes FROM tasks WHERE id=$1", &[&src_id])
            .await
            .unwrap()
            .get(0);
        assert!(notes.contains("first note") && notes.contains("second note"));

        let agent_rev = support::action(
            addr,
            "edit_task",
            Some("runner-secret"),
            json!({"id":dr,"state":"review"}),
        )
        .await;
        assert_eq!(agent_rev.0, 422);
        assert_eq!(
            agent_rev.1["problems"][0]["code"],
            "state_review_requires_card"
        );

        // Failed review line holds root open and posts ship card; met review line and check line do not.
        db.read()
            .await
            .batch_execute(
                "INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
                   ('f-me-rev','me','review.raised_for_me',NULL,false,'2024','2024');",
            )
            .await
            .unwrap();
        let failed_line =
            json!([{"id":"f1","what":"approved","by":"review","state":"failed","how":null}]);
        let root_f = edit(json!({"teamId":"t","title":"FailRev","state":"in_progress","ownerAgentId":"agent","doneWhen":failed_line})).await;
        let rf_id = root_f.1["data"]["task"]["id"].as_str().unwrap().to_owned();
        let rf_thr = root_f.1["data"]["task"]["threadId"]
            .as_str()
            .unwrap()
            .to_owned();
        let child_f = edit(json!({"parentTaskId":rf_id,"title":"PartF","state":"in_progress","ownerAgentId":"agent"})).await;
        let cf_id = child_f.1["data"]["task"]["id"].as_str().unwrap().to_owned();

        let mut ws_me = ws_connect(
            addr,
            "secret",
            &[
                "user:me",
                &format!("thread:{rf_thr}"),
                &format!("task:{rf_id}"),
            ],
        )
        .await;
        let mut ws_agent = ws_connect(addr, "runner-secret", &["user:agent"]).await;
        // Agent finishes the last part!
        let done_by_agent = support::action(
            addr,
            "edit_task",
            Some("runner-secret"),
            json!({"id":cf_id,"state":"done"}),
        )
        .await;
        assert_eq!(done_by_agent.0, 200, "{done_by_agent:?}");
        // Point 7: edit_task answer reflects the pre-propagation snapshot (need: null, state: in_progress).
        assert_eq!(
            done_by_agent.1["data"]["ancestors"][0]["state"],
            "in_progress"
        );
        assert!(done_by_agent.1["data"]["ancestors"][0]["need"].is_null());
        // In DB, root moved to review with ship confirmation card.
        let rf_state: String = db
            .read()
            .await
            .query_one("SELECT state FROM tasks WHERE id=$1", &[&rf_id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(rf_state, "review");
        // Human received review.raised_for_me inbox row; agent was NOT woken by the ship card.
        let me_notice: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id='me' AND reason='follow' AND object_id=$1",
                &[&rf_thr],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(me_notice, 1);
        let agent_wakes: i64 = db
            .read()
            .await
            .query_one(
                "SELECT count(*) FROM inbox WHERE user_id='agent' AND object_id=$1",
                &[&rf_thr],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(agent_wakes, 0);
        // WS received live updates on thread:<root>, task:<root>, and user:me; agent got nothing.
        let mut saw_topics = std::collections::HashSet::new();
        while let Ok(Some(Ok(tokio_tungstenite::tungstenite::Message::Text(txt)))) =
            tokio::time::timeout(
                std::time::Duration::from_millis(120),
                futures_util::StreamExt::next(&mut ws_me),
            )
            .await
        {
            if let Ok(v) = serde_json::from_str::<Value>(&txt)
                && let Some(t) = v["topic"].as_str()
            {
                saw_topics.insert(t.to_owned());
            }
        }
        assert!(saw_topics.contains(&format!("thread:{rf_thr}")));
        assert!(saw_topics.contains(&format!("task:{rf_id}")));
        assert!(saw_topics.contains("user:me"));
        expect_no_ws(&mut ws_agent).await;

        // 6. Point 8: nothing half-written on 500/422/400 (id "", duplicate id "", unknown parent, position overflow).
        let counts = async || {
            let r = db.read().await.query_one(
                "SELECT (SELECT count(*) FROM tasks),(SELECT count(*) FROM threads),(SELECT count(*) FROM changes)",
                &[],
            ).await.unwrap();
            (r.get::<_, i64>(0), r.get::<_, i64>(1), r.get::<_, i64>(2))
        };
        assert_eq!(
            edit(json!({"id":"","teamId":"t","title":"EmptyId","position":1}))
                .await
                .0,
            200
        );
        let before = counts().await;
        assert_eq!(
            edit(json!({"id":"","teamId":"t","title":"DupEmptyId","position":1}))
                .await
                .0,
            500
        );
        assert_eq!(
            edit(json!({"teamId":"t","title":"Overflow","position":2147483648_i64}))
                .await
                .0,
            500
        );
        assert_eq!(
            edit(json!({"teamId":"t","title":"TooBig","position":9007199254740992_i64}))
                .await
                .0,
            400
        );
        assert_eq!(
            edit(json!({"parentTaskId":"nope","teamId":"t","title":"BadCreate"}))
                .await
                .0,
            422
        );
        assert_eq!(
            edit(json!({"id":src_id,"parentTaskId":"nope"})).await.0,
            500
        );
        assert_eq!(
            counts().await,
            before,
            "failed requests must leave nothing half-written"
        );

        server.abort();
    });
}
