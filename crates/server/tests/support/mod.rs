use serde_json::Value;
use std::net::SocketAddr;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
pub async fn raw_path(
    addr: SocketAddr,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, Value) {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n");
    for (name, value) in headers {
        req.push_str(&format!("{name}: {value}\r\n"));
    }
    if !body.is_empty() {
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("Connection: close\r\n\r\n");
    req.push_str(body);
    socket.write_all(req.as_bytes()).await.unwrap();
    let mut out = String::new();
    socket.read_to_string(&mut out).await.unwrap();
    let (head, payload) = out.split_once("\r\n\r\n").expect("HTTP response");
    (
        head.split_whitespace().nth(1).unwrap().parse().unwrap(),
        serde_json::from_str(payload)
            .unwrap_or_else(|err| panic!("non-JSON body ({head}): {err}: {payload:?}")),
    )
}

pub async fn action(addr: SocketAddr, name: &str, key: Option<&str>, input: Value) -> (u16, Value) {
    let payload = input.to_string();
    let mut headers = vec![("Content-Type", "application/json")];
    if let Some(key) = key {
        headers.push(("X-API-Key", key));
    }
    raw_path(
        addr,
        "POST",
        &format!("/api/actions/{name}"),
        &headers,
        &payload,
    )
    .await
}

pub fn migrated(exercise: impl AsyncFn(&str, &str)) {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut admin = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let schema = format!(
        "server_test_{}_{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    admin
        .batch_execute(&format!("CREATE DATABASE {schema}"))
        .unwrap();
    let test = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut config = url.parse::<postgres::Config>().unwrap();
        config.dbname(&schema);
        hyperidle_storage::migrate(
            &mut config.connect(postgres::NoTls).unwrap(),
            hyperidle_storage::Store::LocalWorkspace,
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../framework/db/drizzle"),
        )
        .unwrap();
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(exercise(&url, &schema));
    }));
    admin
        .batch_execute(&format!("DROP DATABASE {schema} WITH (FORCE)"))
        .unwrap();
    if let Err(e) = test {
        std::panic::resume_unwind(e)
    }
}
