use super::support::raw_path;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
use tokio::net::TcpStream;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async, tungstenite::Message};
pub type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;
pub async fn next_ws(ws: &mut Ws) -> Value {
    let msg = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("ws frame")
        .expect("ws open")
        .expect("ws ok");
    serde_json::from_str(msg.to_text().unwrap()).unwrap()
}

pub async fn ws_connect(addr: SocketAddr, key: &str, topics: &[&str]) -> Ws {
    let (st, tok) = raw_path(
        addr,
        "POST",
        "/api/auth/ws-token",
        &[("Content-Type", "application/json"), ("X-API-Key", key)],
        "{}",
    )
    .await;
    assert_eq!(st, 200, "{tok}");
    let (mut ws, _) = connect_async(format!(
        "ws://{addr}/api/ws?token={}",
        tok["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    assert_eq!(next_ws(&mut ws).await, json!({"type":"connected"}));
    for topic in topics {
        ws.send(Message::Text(
            json!({"type":"subscribe","topic":topic}).to_string().into(),
        ))
        .await
        .unwrap();
        assert_eq!(
            next_ws(&mut ws).await,
            json!({"type":"subscribed","topic":topic})
        );
    }
    ws
}

pub async fn expect_no_ws(ws: &mut Ws) {
    let got = tokio::time::timeout(Duration::from_millis(120), ws.next()).await;
    assert!(got.is_err(), "unexpected WS frame: {got:?}");
}
