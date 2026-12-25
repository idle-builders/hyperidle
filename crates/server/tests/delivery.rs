#[path = "support/sockets.rs"]
mod sockets;
mod support;
use serde_json::json;
use sockets::*;
use tokio::net::TcpListener;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn message_delivery() {
    support::migrated(exercise)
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
    db.batch_execute(r#"
 INSERT INTO users(id,name,kind,role,status,created_at,key_hash) VALUES
 ('writer','Writer','human','member','active','2025',encode(sha256('write'),'hex')),
 ('recipient','Editor','ai','agent','active','2025',encode(sha256('read'),'hex')),
 ('third','Viewer','human','member','active','2025',encode(sha256('view'),'hex'));
 INSERT INTO threads(id,participants,created_at,host_kind,host_id,initiator_id,last_active_at) VALUES
 ('t','["writer","recipient"]','2025','user','writer','writer','2025')"#).await.unwrap();
    let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
    let app = hyperidle_server::router(hyperidle_server::Inbox::new(db.clone()), "deployment", "1")
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut private = ws_connect(addr, "read", &["thread:t", "user:recipient"]).await;
    let mut global = ws_connect(addr, "view", &["conversations"]).await;
    let send = async |input| support::action(addr, "send_message", Some("write"), input).await;
    let payload = json!({"threadId":"t","text":"Draft only","clientKey":"secret-client"});
    let (status, result) = send(payload.clone()).await;
    assert_eq!(status, 200, "{result:?}");
    let id = &result["data"]["message"]["id"];
    let frame = next_ws(&mut private).await;
    assert_eq!(frame["data"]["after"]["payload"]["text"], "Draft only");
    let wake = next_ws(&mut private).await;
    let row = db
        .read()
        .await
        .query_one(
            "SELECT change_id FROM inbox WHERE id=$1 AND user_id='recipient'",
            &[&wake["data"]["id"].as_str()],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, String>(0), frame["data"]["id"]);
    let public = next_ws(&mut global).await;
    assert_eq!(
        public["data"]["after"],
        json!({"threadId":"t","messageId":id,"senderId":"writer"})
    );
    assert_eq!(send(payload).await.1, result);
    db.read()
        .await
        .batch_execute("ALTER TABLE inbox ADD CONSTRAINT reject CHECK(false) NOT VALID")
        .await
        .unwrap();
    assert_eq!(send(json!({"threadId":"t","text":"Rollback"})).await.0, 503);
    expect_no_ws(&mut private).await;
    expect_no_ws(&mut global).await;
    db.read()
        .await
        .batch_execute("ALTER TABLE inbox DROP CONSTRAINT reject")
        .await
        .unwrap();
    assert_eq!(
        send(json!({"threadId":"t","messageId":id,"version":result["data"]["message"]["version"],"text":"Edited only"}))
            .await
            .0,
        200
    );
    let public = next_ws(&mut global).await.to_string();
    for private_value in ["Draft only", "Edited only", "secret-client"] {
        assert!(!public.contains(private_value))
    }
    server.abort();
}
