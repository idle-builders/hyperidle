//! The live connection a huddle hangs on: who a signal goes to and in whose name, and when a
//! person who is gone is taken out. The old server's ws.test.ts.
use crate::support;
#[allow(dead_code)]
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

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
            if let Message::Text(text) = ws.next().await.unwrap().unwrap() {
                return serde_json::from_str::<Value>(&text).unwrap();
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), next)
        .await
        .expect("a frame")
}

async fn socket(addr: SocketAddr, key: &str) -> Ws {
    let ticket = post(addr, "/api/auth/ws-token", key, json!({})).await;
    let token = ticket["token"].as_str().unwrap();
    let (mut ws, _) = connect_async(format!("ws://{addr}/api/ws?token={token}"))
        .await
        .unwrap();
    assert_eq!(frame(&mut ws).await, json!({"type":"connected"}));
    ws
}

async fn say(ws: &mut Ws, frame: Value) {
    ws.send(Message::Text(frame.to_string().into()))
        .await
        .unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn huddle_signals() {
    support::migrated(exercise)
}

async fn exercise(url: &str, schema: &str) {
    let (db, connection) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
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
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let app = hyperidle_server::router(inbox, "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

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

    // Taken out only when the last socket closes.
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
    ada.close(None).await.unwrap();
    // A signal through the other socket is answered, so the close has been handled.
    say(
        &mut ada_too,
        json!({"type":"signal","huddleId":id,"to":"ben","data":data}),
    )
    .await;
    assert_eq!(frame(&mut ben).await["from"], "ada");
    assert_eq!(inside().await, ["ada", "ben"]);
    ada_too.close(None).await.unwrap();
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
