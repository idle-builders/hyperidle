use crate::heard;
use crate::sockets;
use crate::support;
use hyperidle_http::websocket::Message;
use serde_json::{Value, json};
use sockets::*;
use std::{net::SocketAddr, time::Duration};

use crate::sockets::Ws;

async fn next_text(ws: &mut Ws) -> String {
    let frame = tokio::time::timeout(Duration::from_secs(2), ws.receive())
        .await
        .expect("ws frame")
        .expect("ws ok");
    sockets::text(&frame).to_owned()
}

async fn ws_connect_runner(addr: SocketAddr, key: &str) -> Ws {
    let mut ws = sockets::connect(addr, "/api/ws?runner=1", key)
        .await
        .unwrap();
    assert_eq!(next_ws(&mut ws).await, json!({"type":"connected"}));
    ws
}

async fn expect_closed(ws: &mut Ws) {
    let frame = tokio::time::timeout(Duration::from_secs(2), ws.receive())
        .await
        .expect("close frame timeout");
    assert!(
        matches!(frame, Ok(Message::Close(_))),
        "expected closed socket, got {frame:?}"
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn huddles() {
    support::migrated(exercise);
}

async fn exercise(url: &str, schema: &str) {
    let (db, conn) = url
        .parse::<hyperidle_pg::Config>()
        .unwrap()
        .dbname(schema)
        .connect()
        .await
        .unwrap();
    tokio::spawn(conn);
    db.batch_execute(r#"INSERT INTO users(id,name,kind,role,status,created_at,key_hash)
      SELECT id,id,'human','member','active','2025',encode(sha256(convert_to(id,'UTF8')),'hex') FROM unnest(array['ada','ben','cal']) id;
      INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at,title) VALUES('t','["ada","ben"]','2025','user','ada','ada','2025','Call');"#).await.unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let inbox = heard::inbox(db.clone(), url).await;
    let app = hyperidle_server::router(inbox.clone(), "deployment", "1").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(hyperidle_server::serve(listener, app));
    let mut ada = ws_connect(addr, "ada", &["thread:t"]).await;
    let mut ben = ws_connect(addr, "ben", &[]).await;
    let other = ws_connect(addr, "ben", &[]).await;
    let mut ben_runner = ws_connect_runner(addr, "ben").await;
    let mut cal = ws_connect(addr, "cal", &[]).await;

    // Start huddle and observe preserved thread.message start event.
    let (status, body) = support::action(
        addr,
        "send_message",
        Some("ada"),
        json!({"threadId":"t","huddle":{}}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let id = body["data"]["message"]["id"].as_str().unwrap().to_owned();
    let heard = json!({"type":"update","topic":"thread:t"});
    assert_eq!(next_ws(&mut ada).await, heard);
    let in_call = Message::Text(json!({"type":"huddle","huddleId":id}).to_string());
    ada.send(in_call.clone()).await.unwrap();

    let signal = |to: &str, data: Value| {
        Message::Text(
            json!({"type":"signal","huddleId":id,"from":"cal","to":to,"data":data}).to_string(),
        )
    };
    let denied = json!({"type":"signal_denied","huddleId":id});

    // Cannot signal before peer joins.
    ada.send(signal("ben", json!({"offer":1}))).await.unwrap();
    assert_eq!(next_ws(&mut ada).await, denied);

    // Join huddle and verify preserved thread.changed join event.
    let (status, body) = support::action(
        addr,
        "adjust_thread",
        Some("ben"),
        json!({"id":"t","message":{"id":id,"huddle":"join"}}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(next_ws(&mut ada).await, heard);

    // Transcript plain message during live huddle carries fold mark and thread.message event.
    let (status, body) = support::action(
        addr,
        "send_message",
        Some("ben"),
        json!({"threadId":"t","text":"transcript line"}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(next_ws(&mut ada).await, heard);

    // Signals go only to the windows that state the call; the answer says the server has read it.
    ben.send(in_call.clone()).await.unwrap();
    ben.send(Message::Text(
        json!({"type":"unsubscribe","topic":"x"}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(next_ws(&mut ben).await["type"], "unsubscribed");

    // Dropping one of two browser sockets keeps ben in the huddle.
    drop(other);

    // Bidirectional two-person relay: spoofed `from` overridden, omitted `data` becomes null,
    // isolated from non-participant `cal` and from `ben`'s runner socket.
    ada.send(signal("ben", json!({"offer":1}))).await.unwrap();
    assert_eq!(
        next_ws(&mut ben).await,
        json!({"type":"signal","huddleId":id,"from":"ada","data":{"offer":1}})
    );
    expect_no_ws(&mut ben_runner).await;
    expect_no_ws(&mut cal).await;

    ben.send(Message::Text(
        json!({"type":"signal","huddleId":id,"to":"ada"}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(
        next_ws(&mut ada).await,
        json!({"type":"signal","huddleId":id,"from":"ben","data":null})
    );

    // A runner socket signals as its person.
    ben_runner
        .send(signal("ada", json!({"answer":1})))
        .await
        .unwrap();
    assert_eq!(
        next_ws(&mut ada).await,
        json!({"type":"signal","huddleId":id,"from":"ben","data":{"answer":1}})
    );
    expect_no_ws(&mut ben_runner).await;

    // Non-participant cannot send signals.
    cal.send(signal("ben", json!({"offer":1}))).await.unwrap();
    assert_eq!(next_ws(&mut cal).await, denied);
    expect_no_ws(&mut ben).await;

    // Anything that is not a command comes back word for word.
    for raw in [
        "not-json".to_owned(),
        "[]".to_owned(),
        "null".to_owned(),
        json!({"type":"subscribe"}).to_string(),
        json!({"type":"subscribe","topic":""}).to_string(),
        json!({"type":"nope","topic":"users"}).to_string(),
        json!({"type":"signal"}).to_string(),
        json!({"type":"signal","huddleId":id}).to_string(),
        json!({"type":"signal","to":"ben"}).to_string(),
        json!({"type":"signal","huddleId":123,"to":"ben"}).to_string(),
        json!({"type":"signal","huddleId":id,"to":456}).to_string(),
    ] {
        ada.send(Message::Text(raw.clone())).await.unwrap();
        assert_eq!(next_text(&mut ada).await, raw);
    }
    // A binary frame is never relayed.
    ada.send(Message::Binary(vec![0u8; 4096])).await.unwrap();
    assert_eq!(next_text(&mut ada).await, "binary");
    expect_no_ws(&mut ben).await;
    // A large signal is relayed like any other.
    let big = "x".repeat(70_000);
    ada.send(signal("ben", json!(big))).await.unwrap();
    assert_eq!(next_ws(&mut ben).await["data"], big);

    // Empty huddleId / empty to are denied without relaying.
    ada.send(Message::Text(
        json!({"type":"signal","huddleId":"","to":"ben","data":{}}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(
        next_ws(&mut ada).await,
        json!({"type":"signal_denied","huddleId":""})
    );
    ada.send(Message::Text(
        json!({"type":"signal","huddleId":id,"to":"","data":{}}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(next_ws(&mut ada).await, denied);

    // Socket remains healthy after malformed/binary/oversized frames.
    ada.send(signal("ben", json!({"ice":2}))).await.unwrap();
    assert_eq!(
        next_ws(&mut ben).await,
        json!({"type":"signal","huddleId":id,"from":"ada","data":{"ice":2}})
    );

    // Revocation: removing thread membership denies signaling.
    db.read()
        .await
        .execute(
            "UPDATE threads SET participants='[\"ada\"]' WHERE id='t'",
            &[],
        )
        .await
        .unwrap();
    ada.send(signal("ben", json!({"offer":1}))).await.unwrap();
    assert_eq!(next_ws(&mut ada).await, denied);
    expect_no_ws(&mut ben).await;
    db.read()
        .await
        .execute(
            "UPDATE threads SET participants='[\"ada\",\"ben\"]' WHERE id='t'",
            &[],
        )
        .await
        .unwrap();

    // Revocation: legacy redacted payload (`"redacted":true`) must deny signaling.
    let saved_payload: String = db
        .read()
        .await
        .query_one("SELECT payload FROM messages WHERE id=$1", &[&id])
        .await
        .unwrap()
        .get(0);
    let mut redacted_payload: Value = serde_json::from_str(&saved_payload).unwrap();
    redacted_payload["redacted"] = json!(true);
    db.read()
        .await
        .execute(
            "UPDATE messages SET payload=$2 WHERE id=$1",
            &[&id, &redacted_payload.to_string()],
        )
        .await
        .unwrap();
    ada.send(signal("ben", json!({"offer":2}))).await.unwrap();
    assert_eq!(next_ws(&mut ada).await, denied);
    expect_no_ws(&mut ben).await;
    db.read()
        .await
        .execute(
            "UPDATE messages SET payload=$2 WHERE id=$1",
            &[&id, &saved_payload],
        )
        .await
        .unwrap();

    let payload = async || -> Value {
        let row = db
            .read()
            .await
            .query_one("SELECT payload FROM messages WHERE id=$1", &[&id])
            .await
            .unwrap();
        serde_json::from_str(row.get(0)).unwrap()
    };
    // A lost line takes nobody out; the window that stated the call and states none does at once,
    // whatever else of theirs stays open.
    drop(ben_runner);
    expect_no_ws(&mut ada).await;
    assert!(payload().await["people"][1]["leftAt"].is_null());

    let none = Message::Text(json!({"type":"huddle","huddleId":null}).to_string());
    ben.send(in_call.clone()).await.unwrap();
    ben.send(none.clone()).await.unwrap();
    assert_eq!(next_ws(&mut ada).await, heard);
    assert!(!payload().await["people"][1]["leftAt"].is_null());
    assert!(payload().await["endedAt"].is_null());
    ada.send(signal("ben", json!({"offer":3}))).await.unwrap();
    assert_eq!(next_ws(&mut ada).await, denied);

    // Stale key regression: receiver key rotated while connected -> delivery closes stale socket
    // without leaking the signal, and the old key opens nothing.
    let mut ben = ws_connect(addr, "ben", &[]).await;
    let (status, body) = support::action(
        addr,
        "adjust_thread",
        Some("ben"),
        json!({"id":"t","message":{"id":id,"huddle":"join"}}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let _rejoin_ev = next_ws(&mut ada).await;
    ben.send(in_call.clone()).await.unwrap();
    ben.send(Message::Text(
        json!({"type":"unsubscribe","topic":"x"}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(next_ws(&mut ben).await["type"], "unsubscribed");
    db.read()
        .await
        .execute(
            "UPDATE users SET key_hash=encode(sha256('ben-rotated'::bytea),'hex') WHERE id='ben'",
            &[],
        )
        .await
        .unwrap();
    assert!(sockets::connect(addr, "/api/ws", "ben").await.is_err());
    ada.send(signal("ben", json!({"offer":4}))).await.unwrap();
    expect_closed(&mut ben).await;
    assert_eq!(next_ws(&mut ada).await, heard);

    // Stale key regression: sender key rotated while connected -> sending signal closes sender
    // socket without relaying to peer, and ends huddle when sender was last in.
    let mut ben2 = ws_connect(addr, "ben-rotated", &["thread:t"]).await;
    let (status, body) = support::action(
        addr,
        "adjust_thread",
        Some("ben-rotated"),
        json!({"id":"t","message":{"id":id,"huddle":"join"}}),
    )
    .await;
    assert_eq!(status, 200, "{body}");
    let _ = next_ws(&mut ben2).await;
    let _ = next_ws(&mut ada).await;
    ben2.send(in_call.clone()).await.unwrap();
    ben2.send(Message::Text(
        json!({"type":"unsubscribe","topic":"x"}).to_string(),
    ))
    .await
    .unwrap();
    assert_eq!(next_ws(&mut ben2).await["type"], "unsubscribed");

    db.read()
        .await
        .execute(
            "UPDATE users SET key_hash=encode(sha256('ada-rotated'::bytea),'hex') WHERE id='ada'",
            &[],
        )
        .await
        .unwrap();
    ada.send(signal("ben", json!({"offer":5}))).await.unwrap();
    expect_closed(&mut ada).await;
    assert_eq!(next_ws(&mut ben2).await, heard);

    ben2.send(none).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), async {
        while payload().await["endedAt"].is_null() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    server.abort();
}
