use super::support::raw_path;
use hyperidle_http::{
    Client,
    websocket::{self, Message, WebSocket},
};
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
pub type Ws = WebSocket;

pub async fn connect(url: impl AsRef<str>) -> Result<Ws, hyperidle_http::Error> {
    websocket::connect(&Client::default(), url.as_ref()).await
}

pub fn text(message: &Message) -> &str {
    match message {
        Message::Text(text) => text,
        other => panic!("not text: {other:?}"),
    }
}

pub async fn next_ws(ws: &mut Ws) -> Value {
    let msg = tokio::time::timeout(Duration::from_secs(2), ws.receive())
        .await
        .expect("ws frame")
        .expect("ws ok");
    serde_json::from_str(text(&msg)).unwrap()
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
    let mut ws = connect(format!(
        "ws://{addr}/api/ws?token={}",
        tok["token"].as_str().unwrap()
    ))
    .await
    .unwrap();
    assert_eq!(next_ws(&mut ws).await, json!({"type":"connected"}));
    for topic in topics {
        ws.send(Message::Text(
            json!({"type":"subscribe","topic":topic}).to_string(),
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
    let got = tokio::time::timeout(Duration::from_millis(120), ws.receive()).await;
    assert!(got.is_err(), "unexpected WS frame: {got:?}");
}
