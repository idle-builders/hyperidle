//! Typing writes the document at once; history and readers hear of one change per burst.
use crate::heard;
use crate::sockets::*;
use crate::support;
use hyperidle_server::Inbox;
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc};
use tokio::{net::TcpListener, sync::RwLock};

const SEED: &str = "
 INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
   ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
   ('other','Other','human','member','active','2025',encode(sha256('other-secret'),'hex')),
   ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
 INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
 INSERT INTO user_teams(user_id,team_id) VALUES ('me','t'),('other','t');
 INSERT INTO follows(id,user_id,event,object_id,paused,created_at,updated_at) VALUES
   ('f','other','document.changed',NULL,false,'2025','2025');
 INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES
   ('w','t','Watch',false,'2025','2025');
 INSERT INTO workflow_steps(id,workflow_id,position,who,event,created_at,updated_at) VALUES
   ('s','w',0,'{\"type\":\"person\",\"userId\":\"other\"}','document.changed','2025','2025');
 INSERT INTO plugins(id,name,version,state,scope_kind,scope_team_id,source_kind,source_address,installed_at,updated_at) VALUES
   ('p','p','1.0.0','enabled','team','t','bundled','p','2025','2025');
 INSERT INTO plugin_contributions(id,plugin_id,kind,entity_id,created_at) VALUES
   ('pc','p','document','doc','2025');
";

struct Server {
    addr: SocketAddr,
    inbox: Inbox,
    db: Arc<RwLock<hyperidle_pg::Client>>,
    url: String,
    schema: String,
}

async fn connect(url: &str, schema: &str) -> hyperidle_pg::Client {
    let (db, conn) = url
        .parse::<hyperidle_pg::Config>()
        .unwrap()
        .dbname(schema)
        .connect()
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute("SET search_path=public").await.unwrap();
    db
}

async fn server(url: &str, schema: &str) -> Server {
    let db = connect(url, schema).await;
    db.batch_execute(SEED).await.unwrap();
    serve(db, url, schema).await
}

async fn serve(db: hyperidle_pg::Client, url: &str, schema: &str) -> Server {
    let db = Arc::new(RwLock::new(db));
    let inbox = heard::inbox(db.clone(), url).await;
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(hyperidle_server::serve(listener, app));
    Server {
        addr,
        inbox,
        db,
        url: url.into(),
        schema: schema.into(),
    }
}

impl Server {
    async fn act(&self, who: &str, name: &str, input: Value) -> (u16, Value) {
        support::action(self.addr, name, Some(who), input).await
    }

    async fn edit(&self, input: Value) -> Value {
        let (status, body) = self.act("secret", "edit_document", input).await;
        assert_eq!(status, 200, "{body}");
        body["data"]["document"].clone()
    }

    async fn types(&self, who: &str, input: Value) -> Value {
        let (status, body) = self.act(who, "type_document", input).await;
        assert_eq!(status, 200, "{body}");
        body["data"].clone()
    }

    async fn refusal(&self, who: &str, input: Value) -> Value {
        let (status, body) = self.act(who, "type_document", input).await;
        assert_eq!(status, 422, "{body}");
        body["problems"][0].clone()
    }

    async fn document(&self, id: &str) -> (String, String, i32, String) {
        let row = self
            .db
            .read()
            .await
            .query_one(
                "SELECT title,body,version,updated_by FROM documents WHERE id=$1",
                &[&id],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1), row.get(2), row.get(3))
    }

    async fn count(&self, sql: &str) -> i64 {
        let row = self
            .db
            .read()
            .await
            .query_one(&format!("SELECT count(*) FROM {sql}"), &[])
            .await
            .unwrap();
        row.get(0)
    }

    /// Who made each change of a document, and what of it differed, oldest first.
    async fn history(&self, id: &str) -> Vec<(String, Value, Value)> {
        let rows = self
            .db
            .read()
            .await
            .query(
                r#"SELECT actor,"before","after" FROM changes WHERE object='document' AND object_id=$1
                   AND kind='changed' ORDER BY ctid"#,
                &[&id],
            )
            .await
            .unwrap();
        let read = |row: &hyperidle_pg::Row, i| serde_json::from_str(row.get(i)).unwrap();
        rows.iter()
            .map(|row| (row.get(0), read(row, 1), read(row, 2)))
            .collect()
    }

    /// As if the burst had begun and last been typed that many seconds earlier.
    async fn age(&self, since: f64, at: f64) {
        self.db
            .read()
            .await
            .execute(
                "UPDATE document_typing SET since=since-make_interval(secs=>$1),
                 at=at-make_interval(secs=>$2)",
                &[&since, &at],
            )
            .await
            .unwrap();
    }

    async fn settle(&self) -> usize {
        self.inbox.settle_typing().await.unwrap()
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn typing_writes_at_once_and_refuses_what_an_edit_would() {
    support::migrated(writes);
}

async fn writes(url: &str, schema: &str) {
    let s = server(url, schema).await;
    s.edit(json!({"id":"doc","title":"Notes","body":"one"}))
        .await;
    let mut typing = ws_connect(s.addr, "other-secret", &["typing:doc"]).await;
    let mut readers = ws_connect(s.addr, "other-secret", &["document:doc", "documents"]).await;

    let typed = s
        .types("secret", json!({"id":"doc","version":1,"body":"one two"}))
        .await;
    assert_eq!(typed, json!({"document":{"id":"doc","version":2}}));
    told(&mut typing, "typing:doc").await;
    assert_eq!(
        s.document("doc").await,
        ("Notes".into(), "one two".into(), 2, "me".into())
    );

    // The other one writes on the version they have: they get the present text, and try again.
    let stale = s
        .refusal("other-secret", json!({"id":"doc","version":1,"body":"uno"}))
        .await;
    assert_eq!(stale["code"], "stale");
    assert_eq!(
        stale["document"],
        json!({"id":"doc","version":2,"title":"Notes","body":"one two"})
    );
    let again = json!({"id":"doc","version":2,"body":"one two three"});
    assert_eq!(
        s.types("other-secret", again).await["document"]["version"],
        3
    );
    let stale = s
        .refusal("secret", json!({"id":"doc","version":2,"title":"Mine"}))
        .await;
    assert_eq!(stale["document"]["body"], "one two three");

    // Nothing differs: the present version, even on an old one, and nothing is written.
    let same = s
        .types(
            "secret",
            json!({"id":"doc","version":1,"body":"one two three"}),
        )
        .await;
    assert_eq!(same["document"]["version"], 3);
    assert_eq!(s.document("doc").await.3, "other");

    // The same request under the same key writes once.
    let key = "00000000-0000-4000-8000-000000000001";
    let input = json!({"id":"doc","version":3,"title":"Log"}).to_string();
    let headers = [
        ("Content-Type", "application/json"),
        ("X-API-Key", "secret"),
        ("X-HyperIdle-Write", key),
    ];
    let send =
        |addr| support::raw_path(addr, "POST", "/api/actions/type_document", &headers, &input);
    // Both copies start before either can finish the write.
    let second = serve(connect(url, schema).await, url, schema).await;
    let mut db = connect(url, schema).await;
    let tx = db.transaction().await.unwrap();
    tx.query_one("SELECT FROM documents WHERE id='doc' FOR UPDATE", &[])
        .await
        .unwrap();
    let observer = connect(url, schema).await;
    let release = async {
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            let waiting = "SELECT count(*) FROM pg_stat_activity
                           WHERE datname=current_database() AND wait_event_type='Lock'";
            while observer
                .query_one(waiting, &[])
                .await
                .unwrap()
                .get::<_, i64>(0)
                < 2
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        tx.commit().await.unwrap();
    };
    let (first, retry, ()) = tokio::join!(send(s.addr), send(second.addr), release);
    assert_eq!(retry, first);
    assert_eq!(first.0, 200, "{first:?}");
    assert_eq!(send(s.addr).await, first);
    assert_eq!(s.document("doc").await.2, 4);
    assert_eq!(s.count("document_typing").await, 1);

    // Readers and history have heard nothing yet.
    assert_eq!(s.history("doc").await, []);
    assert_eq!(s.count("inbox").await, 0);
    assert_eq!(s.count("pending_workflow_events").await, 0);
    expect_no_ws(&mut readers).await;

    s.edit(json!({"id":"app","title":"App","body":"<p>","format":"html"}))
        .await;
    s.edit(json!({"id":"old","title":"Old","body":"x"})).await;
    s.edit(json!({"id":"old","status":"archived"})).await;
    s.edit(json!({"id":"own","title":"Own","scopeKind":"user"}))
        .await;
    for (who, input, code) in [
        (
            "secret",
            json!({"id":"app","version":1,"body":"<b>"}),
            "html_document",
        ),
        (
            "secret",
            json!({"id":"old","version":2,"body":"y"}),
            "status_from_archived",
        ),
        (
            "secret",
            json!({"id":"doc","version":4,"title":" "}),
            "title_required",
        ),
        ("secret", json!({"id":"doc","version":4}), "empty_edit"),
        (
            "other-secret",
            json!({"id":"own","version":1,"body":"y"}),
            "not_found",
        ),
        (
            "secret",
            json!({"id":"none","version":1,"body":"y"}),
            "not_found",
        ),
    ] {
        assert_eq!(s.refusal(who, input.clone()).await["code"], code, "{input}");
    }
    assert_eq!(s.count("document_typing").await, 1);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_burst_is_told_once_when_typing_pauses() {
    support::migrated(settles);
}

async fn settles(url: &str, schema: &str) {
    let s = server(url, schema).await;
    s.edit(json!({"id":"doc","title":"Notes","body":"one"}))
        .await;
    let typing = async |who: &str, version: i32, body: &str| {
        s.types(who, json!({"id":"doc","version":version,"body":body}))
            .await;
    };
    let mut readers = ws_connect(s.addr, "secret", &["document:doc", "documents"]).await;
    typing("secret", 1, "one two").await;
    typing("other-secret", 2, "one two three").await;
    assert_eq!(s.settle().await, 0, "still being typed");

    s.age(1.3, 1.3).await;
    assert_eq!(s.settle().await, 1);
    assert_eq!(
        s.history("doc").await,
        [(
            "other".into(),
            json!({"body":"one"}),
            json!({"id":"doc","body":"one two three"})
        )]
    );
    // One notice for the one who did not type last, and one event for the workflow.
    assert_eq!(s.count("inbox WHERE user_id='other'").await, 0);
    assert_eq!(s.count("pending_workflow_events").await, 1);
    assert_eq!(
        s.count("plugin_contributions WHERE detached_by='other'")
            .await,
        1
    );
    let mut topics = [next_ws(&mut readers).await, next_ws(&mut readers).await]
        .map(|frame| frame["topic"].as_str().unwrap().to_owned());
    topics.sort();
    assert_eq!(topics, ["document:doc", "documents"]);
    assert_eq!(s.settle().await, 0);

    typing("secret", 3, "1").await;
    s.age(1.3, 1.3).await;
    assert_eq!(s.settle().await, 1);
    assert_eq!(s.count("inbox WHERE user_id='other'").await, 1);

    // Text that is back where it was is no change, but who opened it in between reads it again.
    let changes = s.history("doc").await.len();
    typing("secret", 4, "12").await;
    let mut late = ws_connect(s.addr, "secret", &["document:doc"]).await;
    typing("secret", 5, "1").await;
    s.age(1.3, 1.3).await;
    assert_eq!(s.settle().await, 1);
    assert_eq!(s.history("doc").await.len(), changes);
    told(&mut late, "document:doc").await;
    assert_eq!(s.count("document_typing").await, 0);

    // Typing that never pauses is told ten seconds after it began.
    typing("secret", 6, "long").await;
    s.age(9.0, 0.0).await;
    assert_eq!(s.settle().await, 0);
    s.age(1.0, 0.0).await;
    assert_eq!(s.settle().await, 1);

    // The title as a heading stays under whoever types it, and comes off with the next write.
    typing("secret", 7, "# Notes\n\nText").await;
    s.age(1.3, 1.3).await;
    assert_eq!(s.settle().await, 1);
    assert_eq!(s.document("doc").await.1, "# Notes\n\nText");
    s.edit(json!({"id":"doc","version":8,"status":"active"}))
        .await;
    assert_eq!(s.document("doc").await.1, "Text");
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn another_write_tells_the_burst_first() {
    support::migrated(other_writes);
}

async fn other_writes(url: &str, schema: &str) {
    let s = server(url, schema).await;
    s.edit(json!({"id":"doc","title":"Notes","body":"one"}))
        .await;
    s.edit(json!({"id":"leaf","title":"Leaf","body":"a","parent":{"kind":"document","id":"doc"}}))
        .await;
    s.types("other-secret", json!({"id":"doc","version":1,"body":"two"}))
        .await;
    let saved = s.edit(json!({"id":"doc","version":2,"body":"three"})).await;
    assert_eq!(saved["version"], 3);
    assert_eq!(
        s.history("doc").await,
        [
            (
                "other".into(),
                json!({"body":"one"}),
                json!({"id":"doc","body":"two"})
            ),
            (
                "me".into(),
                json!({"id":"doc","body":"two","updatedBy":"other"}),
                json!({"id":"doc","body":"three","updatedBy":"me"})
            ),
        ]
    );

    // A child that a move takes out of sight: its burst is told before that.
    s.types("other-secret", json!({"id":"leaf","version":1,"body":"ab"}))
        .await;
    s.edit(json!({"id":"doc","scopeKind":"user","scopeId":"me"}))
        .await;
    let history = s.history("leaf").await;
    assert_eq!(history.len(), 2, "{history:?}");
    assert_eq!(history[0].2, json!({"id":"leaf","body":"ab"}));
    assert_eq!(history[1].2["scopeKind"], "user");
    assert_eq!(s.count("document_typing").await, 0);
    let gone = json!({"id":"leaf","version":3,"body":"abc"});
    assert_eq!(s.refusal("other-secret", gone).await["code"], "not_found");
    let mut other = connect_ws(s.addr).await;
    assert_eq!(other_may_follow(&mut other).await, "forbidden");
}

async fn connect_ws(addr: SocketAddr) -> Ws {
    ws_connect(addr, "other-secret", &[]).await
}

async fn other_may_follow(ws: &mut Ws) -> String {
    ws.send(hyperidle_http::websocket::Message::Text(
        json!({"type":"subscribe","topic":"typing:leaf"}).to_string(),
    ))
    .await
    .unwrap();
    next_ws(ws).await["type"].as_str().unwrap().to_owned()
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_cursor_reaches_who_follows_the_typing_and_sees_the_document() {
    support::migrated(cursors);
}

async fn cursors(url: &str, schema: &str) {
    let s = server(url, schema).await;
    let second = serve(connect(url, schema).await, url, schema).await;
    s.edit(json!({"id":"doc","title":"Notes","body":"one"}))
        .await;
    let mut near = ws_connect(s.addr, "other-secret", &["typing:doc"]).await;
    let mut far = ws_connect(second.addr, "other-secret", &["typing:doc"]).await;
    // Reads the document, and does not follow its typing.
    let mut reader = ws_connect(s.addr, "other-secret", &["document:doc"]).await;
    let mut mine = ws_connect(s.addr, "secret", &[]).await;
    let say = async |ws: &mut Ws, frame: Value| {
        let text = frame.to_string();
        ws.send(hyperidle_http::websocket::Message::Text(text))
            .await
            .unwrap();
    };
    let cursor = |at: u64| json!({"type":"cursor","document":"doc","version":1,"at":at});

    // Not followed yet, and half a place: both dropped without a word. Whom it says it is from
    // counts for nothing.
    say(&mut mine, cursor(1)).await;
    say(&mut mine, json!({"type":"subscribe","topic":"typing:doc"})).await;
    assert_eq!(next_ws(&mut mine).await["type"], "subscribed");
    say(&mut mine, json!({"type":"cursor","document":"doc","at":2})).await;
    say(
        &mut mine,
        json!({"type":"cursor","document":"doc","at":null}),
    )
    .await;
    let mut claimed = cursor(3);
    claimed["user"] = "other".into();
    say(&mut mine, claimed).await;
    say(&mut mine, json!({"type":"cursor","document":"doc"})).await;
    let placed = json!({"type":"cursor","document":"doc","user":"me","version":1,"at":3});
    let gone = json!({"type":"cursor","document":"doc","user":"me"});
    for ws in [&mut near, &mut far, &mut mine] {
        assert_eq!(next_ws(ws).await, placed);
        assert_eq!(next_ws(ws).await, gone);
    }
    expect_no_ws(&mut reader).await;

    // Out of the other's sight: they still follow, and hear nothing of it.
    s.edit(json!({"id":"doc","scopeKind":"user","scopeId":"me"}))
        .await;
    // A subscription can outlive permission to read.
    say(&mut near, cursor(1)).await;
    say(&mut near, json!({"type":"subscribe","topic":"tasks"})).await;
    assert_eq!(next_ws(&mut near).await["type"], "subscribed");
    say(&mut mine, cursor(2)).await;
    // My own comes back: the announcement has been delivered.
    assert_eq!(next_ws(&mut mine).await["at"], 2);
    expect_no_ws(&mut near).await;
    expect_no_ws(&mut far).await;
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_failed_burst_waits_without_holding_up_the_next() {
    support::migrated(async |url, schema| {
        let s = server(url, schema).await;
        for id in ["bad", "good"] {
            s.edit(json!({"id":id,"title":"Notes","body":"one"})).await;
            s.types("secret", json!({"id":id,"version":1,"body":"two"}))
                .await;
        }
        s.age(2.0, 2.0).await;
        let db = connect(url, schema).await;
        db.batch_execute("ALTER TABLE changes ADD CONSTRAINT fail_one CHECK (object_id <> 'bad' OR kind <> 'changed')").await.unwrap();
        assert!(s.inbox.settle_typing().await.is_err());
        assert_eq!(s.history("good").await.len(), 1);
        assert_eq!(s.count("document_typing WHERE document_id='bad'").await, 1);
        db.batch_execute("ALTER TABLE changes DROP CONSTRAINT fail_one")
            .await
            .unwrap();
        assert_eq!(s.settle().await, 1);
        assert_eq!(s.history("bad").await[0].1, json!({"body":"one"}));
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn two_server_copies_tell_a_burst_once() {
    support::migrated(copies);
}

async fn copies(url: &str, schema: &str) {
    let s = server(url, schema).await;
    let second = Inbox::new(Arc::new(RwLock::new(connect(&s.url, &s.schema).await)));
    for n in 0..8 {
        let id = format!("d{n}");
        s.edit(json!({"id":id,"title":"Notes","body":"one"})).await;
        s.types("secret", json!({"id":id,"version":1,"body":"two"}))
            .await;
    }
    s.age(1.3, 1.3).await;
    let (one, two) = tokio::join!(s.inbox.settle_typing(), second.settle_typing());
    assert_eq!(one.unwrap() + two.unwrap(), 8);
    assert_eq!(s.count("changes WHERE kind='changed'").await, 8);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn the_server_settles_a_burst_by_itself() {
    use crate::copies::{SEED, act, connect, copy};
    support::migrated(async |url, name| {
        let database = format!("{url} dbname={name}");
        let db = connect(&database).await;
        db.batch_execute(SEED).await.unwrap();
        let (_server, addr) = copy(&database, "a", None);
        act(addr, "edit_document", json!({"id":"doc","title":"Notes"})).await;
        act(
            addr,
            "type_document",
            json!({"id":"doc","version":1,"body":"one"}),
        )
        .await;
        let sql = "SELECT count(*) FROM changes WHERE kind='changed'";
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while db.query_one(sql, &[]).await.unwrap().get::<_, i64>(0) == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("never settled");
    });
}
