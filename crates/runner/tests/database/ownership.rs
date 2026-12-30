use crate::support;
use hyperidle_http::{Client as Http, ClientRequest};
use hyperidle_runner::ownership::{Error, Owner};
use hyperidle_storage::{Store, keys::*};
use postgres::{Client, NoTls};
use std::sync::{Arc, Mutex};

fn insert_request(
    db: &mut Client,
    id: &str,
    agent_id: &str,
    status: &str,
    claimed: bool,
    session_id: Option<&str>,
) {
    let (claim_token, claim_expires_at, claimed_by, claimed_at) = if claimed {
        (
            Some(format!("tok-{id}")),
            Some("2099-01-01T00:00:00.000Z"),
            Some("worker-1"),
            Some("2026-01-01T00:00:00.000Z"),
        )
    } else {
        (None, None, None, None)
    };
    db.execute(
        "INSERT INTO agent_session_requests(
            id,source_kind,source_id,stream_id,agent_id,prompt_mode,
            source_correlation_json,idempotency_key,status,
            claimed_by,claimed_at,claim_expires_at,claim_token,session_id,
            created_at,updated_at
        ) VALUES (
            $1,'message',$1,$1,$2,'message',
            '{}',$1,$3,
            $4,$5,$6,$7,$8,
            '2025-01-01T00:00:00.000Z','2025-01-01T00:00:00.000Z'
        )",
        &[
            &id,
            &agent_id,
            &status,
            &claimed_by,
            &claimed_at,
            &claim_expires_at,
            &claim_token,
            &session_id,
        ],
    )
    .unwrap();
}

type RequestState = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

fn request_state(db: &mut Client, id: &str) -> RequestState {
    let row = db
        .query_one(
            "SELECT status,claim_token,claim_expires_at,claimed_by,claimed_at,session_id,updated_at
             FROM agent_session_requests WHERE id=$1",
            &[&id],
        )
        .unwrap();
    (
        row.get(0),
        row.get(1),
        row.get(2),
        row.get(3),
        row.get(4),
        row.get(5),
        row.get(6),
    )
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn competing_devices() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "remote", Store::LocalWorkspace, "db");
    let one = temp.prepare(&url, "one", Store::Runner, "runner-db");
    let two = temp.prepare(&url, "two", Store::Runner, "runner-db");
    let teammate_db = temp.prepare(&url, "teammate", Store::Runner, "runner-db");
    let outsider_db = temp.prepare(&url, "outsider", Store::Runner, "runner-db");
    let mut ws = Client::connect(&remote, NoTls).unwrap();
    ws.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
            ('me','Me','human','founder','active','2025',encode(sha256('person'),'hex')),
            ('teammate','Teammate','human','member','active','2025',encode(sha256('teammate'),'hex')),
            ('other','Other','human','member','active','2025',encode(sha256('other'),'hex'));
         INSERT INTO users(id,name,kind,role,status,created_at,owner_user_id) VALUES
            ('a','A','ai','agent','active','2025','me'),
            ('b','B','ai','agent','idle','2025',NULL),
            ('c','C','ai','agent','active','2025','other'),
            ('d','D','ai','agent','retired','2025','me'),
            ('e','E','ai','agent','inactive','2025','me'),
            ('f','F','ai','agent','active','2025',NULL),
            ('sys','Sys','ai','system','active','2025','me'),
            ('system:propagation','Prop','ai','agent','active','2025','me');
         INSERT INTO teams(id,name,created_at) VALUES('t','Team','2025'),('t2','OtherTeam','2025');
         INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
            ('b','t',false),('me','t',true),('teammate','t',false),
            ('f','t2',false),('me','t2',false),('other','t2',true);",
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let serve = || {
        runtime.block_on(async {
            let (db, io) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
            tokio::spawn(io);
            let app = hyperidle_server::router(
                hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
                "deployment",
                "1",
            )
            .unwrap();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            tokio::spawn(async move { hyperidle_server::serve(listener, app).await });
            addr
        })
    };
    let addr = serve();
    let other_addr = serve();
    let open_as = |url: &str, addr, key: &str| {
        Owner::new(Client::connect(url, NoTls).unwrap(), addr, key).unwrap()
    };
    let open = |url: &str, addr| open_as(url, addr, "person");
    let mut left = open(&one, addr);
    let mut right = open(&two, other_addr);
    let (x, y) = std::thread::scope(|s| {
        let a = s.spawn(|| left.claim("a").unwrap());
        let b = right.claim("a").unwrap();
        (a.join().unwrap(), b)
    });
    assert_ne!(x, y);
    let (mut winner, mut loser, store) = if x {
        (left, right, &one)
    } else {
        (right, left, &two)
    };
    // Automatic claim cannot rotate already-held key or pick up ineligible targets.
    assert!(!loser.claim("a").unwrap());
    assert!(!loser.claim("c").unwrap());
    assert!(!loser.claim("d").unwrap());
    assert!(!loser.claim("e").unwrap());
    assert!(!loser.claim("f").unwrap());
    assert!(!loser.claim("sys").unwrap());
    assert!(!loser.claim("system:propagation").unwrap());
    assert!(!loser.claim("me").unwrap());

    // Non-default-runner teammate cannot automatically claim unowned team agent `b`.
    let mut mate = open_as(&teammate_db, other_addr, "teammate");
    assert!(!mate.claim("b").unwrap());

    // Racing default-runner pickup across two independent servers yields one winner.
    let (bx, by) = std::thread::scope(|s| {
        let a = s.spawn(|| winner.claim("b").unwrap());
        let b = loser.claim("b").unwrap();
        (a.join().unwrap(), b)
    });
    assert_ne!(bx, by);
    if by {
        // Move `b` onto winner so winner holds both `a` and `b` for the cancellation checks.
        winner.take("b").unwrap();
        loser.check().unwrap();
        assert!(loser.cancellation("b").is_none());
    }
    winner.discover().unwrap();
    let mut inspect = Client::connect(store, NoTls).unwrap();
    let held = load_held_agent_runner_keys(&mut inspect).unwrap();
    assert_eq!(
        held.iter().map(|a| a.agent_id.as_str()).collect::<Vec<_>>(),
        ["a", "b"]
    );
    let old = held[0].agent_key.clone();

    // An AI agent key cannot automatically claim another agent.
    let mut as_ai = open_as(&outsider_db, addr, &old);
    assert!(!as_ai.claim("f").unwrap());
    drop(as_ai);

    // Outsider cannot explicitly take an agent they do not own / share a team with.
    let mut outsider = open_as(&outsider_db, addr, "other");
    assert!(matches!(outsider.take("a"), Err(Error::Refused)));
    assert!(matches!(outsider.take("b"), Err(Error::Refused)));

    // Seed pending, claimed, and running requests for `a`, plus pending for `b`.
    insert_request(&mut inspect, "req-a-pending", "a", "pending", false, None);
    insert_request(&mut inspect, "req-a-claimed", "a", "claimed", true, None);
    insert_request(
        &mut inspect,
        "req-a-running",
        "a",
        "running",
        false,
        Some("sess-a"),
    );
    insert_request(&mut inspect, "req-b-pending", "b", "pending", false, None);

    let cancel_a = winner.cancellation("a").unwrap();
    let cancel_b = winner.cancellation("b").unwrap();
    loser.take("a").unwrap();
    winner.check().unwrap();

    // Old device cancels live token plus pending and claimed requests for `a` only.
    assert!(cancel_a.is_cancelled());
    assert!(winner.cancellation("a").is_none());
    assert!(!cancel_b.is_cancelled());
    assert!(winner.cancellation("b").is_some());
    assert_eq!(load_moved_away_agent_ids(&mut inspect).unwrap(), ["a"]);
    let pending_a = request_state(&mut inspect, "req-a-pending");
    assert_eq!(pending_a.0, "cancelled");
    assert_eq!(
        (pending_a.1, pending_a.2, pending_a.3, pending_a.4),
        (None, None, None, None)
    );
    assert_ne!(pending_a.6, "2025-01-01T00:00:00.000Z");
    let claimed_a = request_state(&mut inspect, "req-a-claimed");
    assert_eq!(claimed_a.0, "cancelled");
    assert_eq!(
        (claimed_a.1, claimed_a.2, claimed_a.3, claimed_a.4),
        (None, None, None, None)
    );
    assert_ne!(claimed_a.6, "2025-01-01T00:00:00.000Z");
    let running_a = request_state(&mut inspect, "req-a-running");
    assert_eq!(running_a.0, "running");
    assert_eq!(running_a.5.as_deref(), Some("sess-a"));
    assert_eq!(request_state(&mut inspect, "req-b-pending").0, "pending");

    // Restarted old device cannot retake `a` automatically; if `b` moved while offline,
    // startup check detects 401 and cancels `b`'s pending and claimed requests too.
    insert_request(&mut inspect, "req-b-claimed", "b", "claimed", true, None);
    drop(winner);
    // Explicit move by non-default-runner teammate remains allowed via edit_user.
    mate.take("b").unwrap();
    let mut restarted = open(store, addr);
    assert!(restarted.cancellation("a").is_none());
    assert!(restarted.cancellation("b").is_none());
    assert_eq!(load_moved_away_agent_ids(&mut inspect).unwrap(), ["a", "b"]);
    assert_eq!(request_state(&mut inspect, "req-b-pending").0, "cancelled");
    let claimed_b = request_state(&mut inspect, "req-b-claimed");
    assert_eq!(claimed_b.0, "cancelled");
    assert_eq!(
        (claimed_b.1, claimed_b.2, claimed_b.3, claimed_b.4),
        (None, None, None, None)
    );
    restarted.discover().unwrap();
    assert!(restarted.cancellation("a").is_none());
    assert!(restarted.cancellation("b").is_none());
    assert!(!restarted.claim("a").unwrap());
    assert!(!restarted.claim("b").unwrap());

    // Explicit reclaim restores ownership; a stale 401 cannot revoke the fresh key or cancel its work.
    restarted.take("a").unwrap();
    insert_request(
        &mut inspect,
        "req-a-fresh-pending",
        "a",
        "pending",
        false,
        None,
    );
    insert_request(
        &mut inspect,
        "req-a-fresh-claimed",
        "a",
        "claimed",
        true,
        None,
    );
    let fresh_cancel = restarted.cancellation("a").unwrap();
    assert!(!restarted.rejected("a", &old).unwrap());
    assert!(!fresh_cancel.is_cancelled());
    assert!(restarted.cancellation("a").is_some());
    assert_eq!(
        request_state(&mut inspect, "req-a-fresh-pending").0,
        "pending"
    );
    let fresh_claimed = request_state(&mut inspect, "req-a-fresh-claimed");
    assert_eq!(fresh_claimed.0, "claimed");
    assert_eq!(fresh_claimed.1.as_deref(), Some("tok-req-a-fresh-claimed"));
    loser.check().unwrap();
    assert!(loser.cancellation("a").is_none());

    // When a moved-away agent's key is cleared on the server, discovery picks it up again.
    ws.execute("UPDATE users SET key_hash=NULL WHERE id='b'", &[])
        .unwrap();
    restarted.discover().unwrap();
    assert!(restarted.cancellation("b").is_some());
    assert!(load_moved_away_agent_ids(&mut inspect).unwrap().is_empty());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn discover_filters_and_validation_guards() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let remote = temp.prepare(&url, "disc_ws", Store::LocalWorkspace, "db");
    let runner_url = temp.prepare(&url, "disc_r", Store::Runner, "runner-db");
    let ai_runner_url = temp.prepare(&url, "disc_ai", Store::Runner, "runner-db");
    let bad_runner_url = temp.prepare(&url, "disc_bad", Store::Runner, "runner-db");
    let fresh_runner_url = temp.prepare(&url, "disc_fresh", Store::Runner, "runner-db");
    let mut ws = Client::connect(&remote, NoTls).unwrap();
    let claimed_paths = Arc::new(Mutex::new(Vec::<String>::new()));
    let recorded = claimed_paths.clone();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let addr = runtime.block_on(async move {
        let (db, io) = tokio_postgres::connect(&remote, NoTls).await.unwrap();
        tokio::spawn(io);
        let app = hyperidle_server::router(
            hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
            "deployment",
            "1",
        )
        .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let real = listener.local_addr().unwrap();
        tokio::spawn(hyperidle_server::serve(listener, app.clone()));
        // In front of it: a claim's body is noted and sent on, a body being read only once.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        support::stand_in::serve(listener, std::future::pending(), move |request| {
            let (app, recorded) = (app.clone(), recorded.clone());
            Box::pin(async move {
                if request.head.path() != "/api/runner/claim" {
                    return app.answer(request).await;
                }
                let bytes = request.body(1024 * 1024).await.unwrap();
                let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                recorded
                    .lock()
                    .unwrap()
                    .push(v["id"].as_str().unwrap().to_owned());
                let mut on = ClientRequest::post(format!("http://{real}/api/runner/claim"));
                for name in ["x-api-key", "content-type"] {
                    if let Some(value) = request.head.headers.get(name) {
                        on = on.header(name, std::str::from_utf8(value).unwrap());
                    }
                }
                let answer = Http::default().send(&on.body(bytes)).await.unwrap();
                let status = answer.status();
                let body = answer.bytes(1 << 20).await.unwrap();
                hyperidle_http::Response::new(status).body("application/json", body)
            })
        });
        addr
    });

    // A new workspace has no person yet: there is nobody to run for, which is no refusal.
    let mut fresh = Owner::new(
        Client::connect(&fresh_runner_url, NoTls).unwrap(),
        addr,
        "deployment",
    )
    .unwrap();
    fresh.discover().unwrap();

    ws.batch_execute(
        "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
            ('me','Me','human','founder','active','2025',encode(sha256('person'),'hex')),
            ('other','Other','human','member','active','2025',NULL);
         INSERT INTO users(id,name,kind,role,status,created_at,owner_user_id,key_hash) VALUES
            ('a','A','ai','agent','active','2025','me',NULL),
            ('b','B','ai','agent','idle','2025',NULL,NULL),
            ('c','C','ai','agent','active','2025','other',NULL),
            ('d','D','ai','agent','retired','2025','me',NULL),
            ('e','E','ai','agent','inactive','2025','me',NULL),
            ('f','F','ai','agent','active','2025',NULL,NULL),
            ('held','Held','ai','agent','active','2025','me',encode(sha256('agent-key'),'hex'));
         INSERT INTO teams(id,name,created_at) VALUES('t','Team','2025'),('t2','Team2','2025');
         INSERT INTO user_teams(user_id,team_id,is_default_runner) VALUES
            ('b','t',false),('me','t',true),
            ('f','t2',false),('me','t2',false),('other','t2',true);",
    )
    .unwrap();

    // Control characters in person key are refused before connecting.
    assert!(matches!(
        Owner::new(
            Client::connect(&runner_url, NoTls).unwrap(),
            addr,
            "person\r\n"
        ),
        Err(Error::Refused)
    ));

    // discover() only posts /api/runner/claim for eligible agents (assigned or default-runner active/idle).
    let mut owner =
        Owner::new(Client::connect(&runner_url, NoTls).unwrap(), addr, "person").unwrap();
    owner.discover().unwrap();
    let mut sent = claimed_paths.lock().unwrap().clone();
    sent.sort();
    assert_eq!(sent, ["a", "b"]);

    // After a restart the kept keys are used again: nothing is claimed a second time.
    drop(owner);
    let mut owner =
        Owner::new(Client::connect(&runner_url, NoTls).unwrap(), addr, "person").unwrap();
    owner.discover().unwrap();
    owner.check().unwrap();
    assert!(owner.cancellation("a").is_some() && owner.cancellation("b").is_some());
    assert_eq!(claimed_paths.lock().unwrap().len(), 2);

    // HTTP 400 validation errors from take() surface as Error::Refused, not Unavailable.
    assert!(matches!(owner.take(""), Err(Error::Refused)));

    // Non-human key is refused by discover().
    let mut ai_owner = Owner::new(
        Client::connect(&ai_runner_url, NoTls).unwrap(),
        addr,
        "agent-key",
    )
    .unwrap();
    assert!(matches!(ai_owner.discover(), Err(Error::Refused)));

    // An empty stored agent_id paired with the deployment key must be refused by check/new.
    let mut bad_db = Client::connect(&bad_runner_url, NoTls).unwrap();
    persist_agent_runner_key(&mut bad_db, "", "deployment", "2026-01-01T00:00:00.000Z").unwrap();
    assert!(matches!(
        Owner::new(bad_db, addr, "person"),
        Err(Error::Refused)
    ));
}
