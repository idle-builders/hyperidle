use hyperidle_http::{
    Client, ClientRequest,
    websocket::{self, Message, WebSocket},
};
use serde_json::{Value, json};
use std::{net::SocketAddr, time::Duration};
pub type Ws = WebSocket;

/// Opens `path` of the server, with `key` in the head unless it is empty.
pub async fn connect(addr: SocketAddr, path: &str, key: &str) -> Result<Ws, hyperidle_http::Error> {
    let mut request = ClientRequest::get(format!("ws://{addr}{path}"));
    if !key.is_empty() {
        request = request.header("X-API-Key", key);
    }
    websocket::connect(&Client::default(), request).await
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

/// The next frame says that `topic` changed, and nothing more.
pub async fn told(ws: &mut Ws, topic: &str) {
    assert_eq!(next_ws(ws).await, json!({"type":"update","topic":topic}));
}

pub async fn ws_connect(addr: SocketAddr, key: &str, topics: &[&str]) -> Ws {
    let mut ws = connect(addr, "/api/ws", key).await.unwrap();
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
