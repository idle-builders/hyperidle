//! What a person listening hears of a write: nothing unless it was saved, and only once the
//! saved rows can be read.
use crate::sockets::{expect_no_ws, next_ws, ws_connect};
use crate::support;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn a_write_is_heard_of_only_once_it_is_saved() {
    support::migrated(exercise);
}

async fn exercise(url: &str, schema: &str) {
    let connect = async || {
        let (db, conn) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(schema)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(conn);
        db
    };
    let other = connect().await;
    // Every commit of a change takes a while, and fails while the gate is shut.
    other
        .batch_execute(
            "INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
               ('me','Me','human','member','active','2025',encode(sha256('secret'),'hex')),
               ('system:propagation','HyperIdle','ai','system','active','2025',NULL);
             INSERT INTO teams(id,name,created_at,is_global) VALUES ('t','Team','2025',false);
             INSERT INTO user_teams(user_id,team_id) VALUES ('me','t');
             INSERT INTO threads(id,title,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
               VALUES ('th','Talk','team','t','me','[]','2025','2025');
             CREATE TABLE gate(shut boolean); INSERT INTO gate VALUES (false);
             CREATE FUNCTION at_commit() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN
               PERFORM pg_sleep(0.3);
               IF (SELECT shut FROM gate) THEN RAISE EXCEPTION 'gate shut'; END IF;
               RETURN NULL; END $$;
             CREATE CONSTRAINT TRIGGER at_commit AFTER INSERT ON changes
               DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION at_commit();",
        )
        .await
        .unwrap();
    let inbox = hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(connect().await)))
        .reading_on([connect().await, connect().await]);
    let app = hyperidle_server::router(inbox, "deployment", "1").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));
    let mut ws = ws_connect(
        addr,
        "secret",
        &["tasks", "documents", "users", "conversations"],
    )
    .await;
    let write = async |name: &str, key: &str, input: &Value| {
        support::raw_path(
            addr,
            "POST",
            &format!("/api/actions/{name}"),
            &[
                ("Content-Type", "application/json"),
                ("X-API-Key", "secret"),
                ("X-HyperIdle-Write", key),
            ],
            &input.to_string(),
        )
        .await
    };
    let changes = async || {
        other
            .query_one("SELECT count(*) FROM changes", &[])
            .await
            .unwrap()
            .get::<_, i64>(0)
    };
    let gate = async |shut: bool| {
        other
            .execute("UPDATE gate SET shut=$1", &[&shut])
            .await
            .unwrap();
    };
    let step = json!({"who":{"type":"person","userId":"me"},"schedule":"0 8 * * *","prompt":"Go"});
    let cases = [
        (
            "edit_task",
            json!({"title":"Plan","teamId":"t"}),
            json!({"title":"Child","teamId":"t","parentTaskId":"absent"}),
        ),
        (
            "edit_document",
            json!({"title":"Notes","body":"Text"}),
            json!({"title":"x","parent":{"kind":"document","id":"absent"}}),
        ),
        (
            "edit_workflow",
            json!({"add":[{"teamId":"t","name":"Daily","steps":[step]}]}),
            json!({"run":["absent"]}),
        ),
        (
            "adjust_thread",
            json!({"host":{"kind":"team","id":"t"},"title":"Other talk"}),
            json!({"id":"absent","title":"x"}),
        ),
        (
            "edit_user",
            json!({"name":"Bot","kind":"ai","teams":["Team"]}),
            json!({"id":"absent","name":"x"}),
        ),
        (
            "send_message",
            json!({"threadId":"th","text":"Hello"}),
            json!({"threadId":"absent","text":"Hello"}),
        ),
    ];
    let hear_nothing = async |ws: &mut crate::sockets::Ws| {
        expect_no_ws(ws).await;
    };
    for (n, (name, good, bad)) in cases.into_iter().enumerate() {
        let key = |m: u32| format!("00000000-0000-4000-8000-{:012}", n as u32 * 10 + m);
        let before = changes().await;

        let refused = write(name, &key(1), &bad).await;
        assert_eq!(refused.0, 422, "{name}: {refused:?}");
        hear_nothing(&mut ws).await;

        gate(true).await;
        let failed = write(name, &key(2), &good).await;
        assert_eq!(failed.0, 500, "{name}: {failed:?}");
        hear_nothing(&mut ws).await;
        assert_eq!(changes().await, before, "{name} saved something");
        gate(false).await;

        let again = key(2);
        let (first, ()) = tokio::join!(write(name, &again, &good), async {
            next_ws(&mut ws).await;
            assert!(changes().await > before, "{name} told before it was saved");
        });
        assert_eq!(first.0, 200, "{name}: {first:?}");
        while tokio::time::timeout(Duration::from_millis(200), ws.receive())
            .await
            .is_ok()
        {}

        // A sent message has its own key, in its words.
        if name != "send_message" {
            assert_eq!(write(name, &key(2), &good).await, first, "{name}");
            hear_nothing(&mut ws).await;
        }
    }
    server.abort();
}
