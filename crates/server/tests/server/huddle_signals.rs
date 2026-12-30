//! The live connection a huddle hangs on: who a signal goes to and in whose name, and when a
//! person who is gone is taken out. The old server's ws.test.ts.
use crate::heard;
use crate::support;
use hyperidle_http::websocket::Message;
#[allow(dead_code)]
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};

use crate::sockets::Ws;

async fn post(addr: SocketAddr, path: &str, key: &str, input: Value) -> Value {
    let (status, body) = support::raw_path(
        addr,
        "POST",
        path,
        &[("Content-Type", "application/json"), ("X-API-Key", key)],
        &input.to_string(),
    )
    .await;
    assert_eq!(status, 200, "{path}: {body}");
    body
}

async fn frame(ws: &mut Ws) -> Value {
    let next = async {
        loop {
            if let Message::Text(text) = ws.receive().await.unwrap() {
                return serde_json::from_str::<Value>(&text).unwrap();
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .expect("a frame")
}

async fn socket(addr: SocketAddr, key: &str) -> Ws {
    let mut ws = crate::sockets::connect(addr, "/api/ws", key).await.unwrap();
    assert_eq!(frame(&mut ws).await, json!({"type":"connected"}));
    ws
}

async fn say(ws: &mut Ws, frame: Value) {
    ws.send(Message::Text(frame.to_string())).await.unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn huddle_signals() {
    support::migrated(exercise)
}

async fn exercise(url: &str, schema: &str) {
    let (db, connection) = url
        .parse::<hyperidle_pg::Config>()
        .unwrap()
        .dbname(schema)
        .connect()
        .await
        .unwrap();
    tokio::spawn(connection);
    db.batch_execute(
        r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
          SELECT id,id,'human','member','active','2025',encode(sha256(convert_to(id,'UTF8')),'hex')
          FROM unnest(array['ada','ben','cal']) id;
          INSERT INTO documents(id,title,body,format,status,updated_by,created_at,updated_at)
          VALUES ('doc','Call','','markdown','active','ada','2025','2025');
          INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title)
          VALUES ('t','["ada","ben","cal"]','2025','document','doc','ada','2025','Call');"#,
    )
    .await
    .unwrap();
    let db = Arc::new(tokio::sync::RwLock::new(db));
    let inbox = heard::inbox(db.clone(), url).await;
    let app = hyperidle_server::router(inbox, "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));

    let started = post(
        addr,
        "/api/actions/send_message",
        "ada",
        json!({"threadId":"t","huddle":{}}),
    )
    .await;
    let id = started["data"]["message"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let adjust = |op: &str| json!({"id":"t","message":{"id":id,"huddle":op}});
    post(addr, "/api/actions/adjust_thread", "ben", adjust("join")).await;

    let mut ada = socket(addr, "ada").await;
    let mut ada_too = socket(addr, "ada").await;
    let mut ben = socket(addr, "ben").await;
    say(&mut ada, json!({"type":"huddle","huddleId":id})).await;
    say(&mut ada_too, json!({"type":"huddle","huddleId":id})).await;
    say(&mut ben, json!({"type":"huddle","huddleId":id})).await;

    // Relayed in the socket's own name, whoever the frame says it is from.
    let data = json!({"type":"offer","sdp":{"type":"offer","sdp":"test"}});
    say(
        &mut ada,
        json!({"type":"signal","from":"cal","huddleId":id,"to":"ben","data":data}),
    )
    .await;
    assert_eq!(
        frame(&mut ben).await,
        json!({"type":"signal","from":"ada","huddleId":id,"data":data})
    );

    // Refused for someone who is not in the huddle.
    say(
        &mut ada,
        json!({"type":"signal","huddleId":id,"to":"cal","data":data}),
    )
    .await;
    assert_eq!(
        frame(&mut ada).await,
        json!({"type":"signal_denied","huddleId":id})
    );

    // Membership alone no longer lets Ben receive signals once the document is private.
    post(
        addr,
        "/api/actions/edit_document",
        "ada",
        json!({"id":"doc","scopeKind":"user"}),
    )
    .await;
    say(
        &mut ada,
        json!({"type":"signal","huddleId":id,"to":"ben","data":data}),
    )
    .await;
    assert_eq!(
        frame(&mut ada).await,
        json!({"type":"signal_denied","huddleId":id})
    );
    db.read()
        .await
        .execute(
            "UPDATE documents SET scope_kind=DEFAULT,scope_id=DEFAULT WHERE id='doc'",
            &[],
        )
        .await
        .unwrap();

    // Stating no call takes out only once no window of theirs says the call.
    let inside = async || {
        let row = db
            .read()
            .await
            .query_one("SELECT payload FROM messages WHERE id=$1", &[&id])
            .await
            .unwrap();
        let payload: Value = serde_json::from_str(row.get(0)).unwrap();
        payload["people"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["leftAt"].is_null())
            .map(|p| p["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let none = json!({"type":"huddle","huddleId":null});
    say(&mut ada, none.clone()).await;
    ada.close().await.unwrap();
    // A signal through the other socket has arrived, so the statement has been handled.
    say(
        &mut ada_too,
        json!({"type":"signal","huddleId":id,"to":"ben","data":data}),
    )
    .await;
    assert_eq!(frame(&mut ben).await["from"], "ada");
    assert_eq!(inside().await, ["ada", "ben"]);
    say(&mut ada_too, none).await;
    tokio::time::timeout(Duration::from_secs(10), async {
        while inside().await != ["ben"] {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("ada is taken out");

    let mut ada = socket(addr, "ada").await;
    let denied = json!({"type":"signal_denied","huddleId":id});
    say(
        &mut ada,
        json!({"type":"signal","huddleId":id,"to":"ben","data":data}),
    )
    .await;
    assert_eq!(frame(&mut ada).await, denied);
    post(addr, "/api/actions/adjust_thread", "ben", adjust("leave")).await;
    say(
        &mut ben,
        json!({"type":"signal","huddleId":id,"to":"ada","data":data}),
    )
    .await;
    assert_eq!(frame(&mut ben).await, denied);
    server.abort();
}
