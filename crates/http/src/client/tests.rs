use super::*;
use crate::{Blocking, proxy::Proxies};
use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
};

/// Runs `script` on every connection in turn, with its number, and returns the port.
fn server<T: Send + 'static>(
    connections: usize,
    script: impl Fn(usize, &mut TcpStream) -> T + Send + 'static,
) -> (u16, JoinHandle<Vec<T>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let task = thread::spawn(move || {
        (0..connections)
            .map(|n| script(n, &mut listener.accept().unwrap().0))
            .collect()
    });
    (port, task)
}

/// A request's head and body.
fn read_request(stream: &mut impl Read) -> String {
    let (mut head, mut byte) = (Vec::new(), [0]);
    while !head.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return String::from_utf8(head).unwrap();
        }
        head.push(byte[0]);
    }
    let mut request = String::from_utf8(head).unwrap();
    let length = request
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    request.push_str(&String::from_utf8(body).unwrap());
    request
}

fn url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/x")
}

async fn get(client: &Client, url: String, method: &'static str) -> Result<(u16, Vec<u8>), Error> {
    let response = client.send(&Request::new(method, url)).await?;
    let status = response.status();
    Ok((status, response.bytes(1024).await?))
}

fn kind<T: std::fmt::Debug>(result: Result<T, Error>) -> &'static str {
    match result.unwrap_err() {
        Error::Request => "request",
        Error::Connect(_) => "connect",
        Error::Tls(_) => "tls",
        Error::Timeout => "timeout",
        Error::Broken(_) => "broken",
        Error::Answer => "answer",
        Error::TooLarge => "too large",
        Error::Refused(_) => "refused",
    }
}

#[tokio::test]
async fn a_body_ends_where_the_answer_says() {
    let big = format!(
        "HTTP/1.1 200 OK\r\nx: {}\r\n\r\n",
        "a".repeat(crate::MAX_HEAD)
    );
    let ok = |status, body: &str| Ok((status, body.as_bytes().to_vec()));
    let rows: Vec<(&str, &str, Result<(u16, Vec<u8>), &str>)> = vec![
        (
            "GET",
            "HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhiEXTRA",
            ok(200, "hi"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n2\r\nhi\r\n1;a=b\r\n!\r\n0\r\nt: 1\r\n\r\n",
            ok(200, "hi!"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\n\r\nto the end",
            ok(200, "to the end"),
        ),
        ("GET", "HTTP/1.0 200 OK\r\n\r\nold", ok(200, "old")),
        ("GET", "HTTP/1.1 204 No Content\r\n\r\n", ok(204, "")),
        (
            "GET",
            "HTTP/1.1 304 Not Modified\r\ncontent-length: 9\r\n\r\n",
            ok(304, ""),
        ),
        (
            "HEAD",
            "HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\n",
            ok(200, ""),
        ),
        (
            "GET",
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nlink: x\r\n\r\nHTTP/1.1 201 Created\r\ncontent-length: 1\r\n\r\nk",
            ok(201, "k"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ncontent-length: 3\r\n\r\nhi",
            Err("broken"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n2\r\nhi\r\n",
            Err("broken"),
        ),
        ("GET", "HTTP/1.1 200 OK\r\ncontent-len", Err("broken")),
        ("GET", "", Err("broken")),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ncontent-length: 1\r\ncontent-length: 1\r\n\r\nk",
            Err("answer"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ncontent-length: 1\r\ntransfer-encoding: chunked\r\n\r\n0\r\n\r\n",
            Err("answer"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ntransfer-encoding: gzip, chunked\r\n\r\n",
            Err("answer"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ncontent-length: +1\r\n\r\nk",
            Err("answer"),
        ),
        ("GET", "SSH-2.0\r\n\r\n", Err("answer")),
        ("GET", &big, Err("answer")),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ncontent-length: 2000\r\n\r\n",
            Err("too large"),
        ),
        (
            "GET",
            "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\nffff\r\n",
            Err("broken"),
        ),
    ];
    for (method, answer, expected) in rows {
        let answer = answer.to_owned();
        let shown = answer.chars().take(80).collect::<String>();
        let (port, task) = server(1, move |_, stream| {
            read_request(stream);
            let _ = stream.write_all(answer.as_bytes());
        });
        let got = get(&Client::default(), url(port), method).await;
        match expected {
            Ok(expected) => assert_eq!(got.unwrap(), expected, "{shown:?}"),
            Err(expected) => assert_eq!(kind(got), expected, "{shown:?}"),
        }
        task.join().unwrap();
    }
}

fn keeping() -> Config {
    Config {
        keep: Some(Duration::from_secs(60)),
        ..Config::default()
    }
}

const OK: &[u8] = b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nok";

#[tokio::test]
async fn a_connection_is_used_again_until_the_server_ends_it() {
    // What the first connection sends after its answer, and whether it then closes.
    for (after, close, connections) in [
        (&b""[..], false, 1),
        (&b""[..], true, 2),
        (&b"HTTP/1.1 500 no\r\n\r\n"[..], false, 2),
    ] {
        let (port, task) = server(connections, move |n, stream| {
            let mut seen = vec![read_request(stream)];
            stream.write_all(&[OK, after].concat()).unwrap();
            if connections == 1 {
                seen.push(read_request(stream));
                stream.write_all(OK).unwrap();
            } else if n == 0 && close {
                // Closed by being dropped.
            } else if n == 0 {
                // Kept open: the client must leave it.
                seen.push(read_request(stream));
            }
            seen
        });
        let client = Client::new(keeping());
        for _ in 0..2 {
            let post = Request::post(url(port)).body("write");
            let response = client.send(&post).await.unwrap();
            assert_eq!(response.bytes(10).await.unwrap(), b"ok");
            thread::sleep(Duration::from_millis(50));
        }
        drop(client);
        let seen = task.join().unwrap().concat();
        let posts = seen.iter().filter(|r| r.ends_with("write")).count();
        assert_eq!(posts, 2, "{after:?} {close}: {seen:?}");
        assert!(!seen[0].contains("connection: close"));
    }
}

#[tokio::test]
async fn without_keeping_each_request_says_it_is_the_only_one() {
    let (port, task) = server(1, |_, stream| {
        let request = read_request(stream);
        stream.write_all(OK).unwrap();
        request
    });
    get(&Client::default(), url(port), "GET").await.unwrap();
    assert_eq!(
        task.join().unwrap()[0],
        format!(
            "GET /x HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\naccept: */*\r\nconnection: close\r\n\r\n"
        )
    );
}

#[tokio::test]
async fn a_request_that_may_have_arrived_is_not_sent_again() {
    // The second request goes on the kept connection, which closes without answering.
    for method in ["GET", "POST"] {
        let (port, task) = server(1, |_, stream| {
            read_request(stream);
            stream.write_all(OK).unwrap();
            read_request(stream)
        });
        let listener_gone = task;
        let client = Client::new(keeping());
        get(&client, url(port), method).await.unwrap();
        assert_eq!(kind(get(&client, url(port), method).await), "broken");
        assert!(listener_gone.join().unwrap()[0].starts_with(method));
    }
}

#[tokio::test]
async fn an_answer_to_an_upload_in_progress_is_read() {
    let (port, task) = server(1, |_, stream| {
        let mut start = [0; 100];
        stream.read_exact(&mut start).unwrap();
        stream
            .write_all(
                b"HTTP/1.1 413 Too Large\r\ncontent-length: 2\r\nconnection: close\r\n\r\nno",
            )
            .unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        // Takes in the rest, slowly enough that the client is still sending.
        thread::sleep(Duration::from_millis(100));
        let _ = std::io::copy(stream, &mut std::io::sink());
    });
    let upload = Request::post(url(port)).body(vec![b'a'; 32 << 20]);
    let response = Client::new(keeping()).send(&upload).await.unwrap();
    assert_eq!(response.status(), 413);
    assert_eq!(response.bytes(10).await.unwrap(), b"no");
    task.join().unwrap();
}

#[tokio::test]
async fn a_time_limit_and_a_dropped_answer_close_the_connection() {
    for head in [&b""[..], b"HTTP/1.1 200 OK\r\ncontent-length: 9\r\n\r\nk"] {
        let (port, task) = server(1, move |_, stream| {
            read_request(stream);
            stream.write_all(head).unwrap();
            // Returns once the client closes.
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream.read(&mut [0]).map_err(|e| e.kind())
        });
        let request = Request::get(url(port)).timeout(Duration::from_millis(100));
        let got = async { Client::new(keeping()).send(&request).await?.bytes(99).await }.await;
        assert_eq!(kind(got), "timeout");
        assert_eq!(task.join().unwrap(), [Ok(0)]);
    }
}

#[tokio::test]
async fn what_cannot_be_sent_is_refused() {
    let client = Client::default();
    for request in [
        Request::get("ftp://a/"),
        Request::get("http://user@127.0.0.1/"),
        Request::get("http://127.0.0.1:1/").header("x", "a\r\nb: c"),
        Request::get("http://127.0.0.1:1/").header("x y", "a"),
    ] {
        assert_eq!(kind(client.send(&request).await.map(|_| ())), "request");
    }
    let nobody = Request::get("http://127.0.0.1:1/");
    assert_eq!(kind(client.send(&nobody).await.map(|_| ())), "connect");
}

#[tokio::test]
async fn an_upgrade_hands_over_the_connection_and_what_came_with_it() {
    let (port, task) = server(1, |_, stream| {
        read_request(stream);
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nupgrade: x\r\n\r\nfirst")
            .unwrap();
        let mut said = [0; 4];
        stream.read_exact(&mut said).unwrap();
        said
    });
    let response = Client::default()
        .send(&Request::get(url(port)))
        .await
        .unwrap();
    let (mut stream, early) = response.upgrade().unwrap();
    assert_eq!(early, b"first");
    stream.write_all(b"back").await.unwrap();
    assert_eq!(task.join().unwrap(), [*b"back"]);
}

macro_rules! certificate {
    ($name:literal) => {
        include_bytes!(concat!("../../../server/tests/certificates/", $name))
    };
}

fn acceptor(pem: &[u8]) -> native_tls::TlsAcceptor {
    let identity = native_tls::Identity::from_pkcs8(pem, certificate!("key.pem"));
    native_tls::TlsAcceptor::new(identity.unwrap()).unwrap()
}

fn trusting(ca: &[u8]) -> Config {
    let tls = native_tls::TlsConnector::builder()
        .add_root_certificate(native_tls::Certificate::from_pem(ca).unwrap())
        .build()
        .unwrap();
    Config {
        tls: Some(tls),
        ..keeping()
    }
}

#[tokio::test]
async fn only_a_certificate_for_the_name_from_a_trusted_authority_is_taken() {
    for (server_pem, ca, host, good) in [
        (
            &certificate!("loopback.pem")[..],
            &certificate!("ca.pem")[..],
            "127.0.0.1",
            true,
        ),
        (
            certificate!("localhost.pem"),
            certificate!("ca.pem"),
            "localhost",
            true,
        ),
        (
            certificate!("localhost.pem"),
            certificate!("ca.pem"),
            "127.0.0.1",
            false,
        ),
        (
            certificate!("expired.pem"),
            certificate!("ca.pem"),
            "localhost",
            false,
        ),
        (
            certificate!("localhost.pem"),
            certificate!("other-ca.pem"),
            "localhost",
            false,
        ),
    ] {
        let tls = acceptor(server_pem);
        let (port, task) = server(1, move |_, stream| {
            let Ok(mut stream) = tls.accept(stream) else {
                return false;
            };
            let request = read_request(&mut stream);
            stream.write_all(OK).unwrap();
            request.starts_with("GET /x ")
        });
        let got = get(
            &Client::new(trusting(ca)),
            format!("https://{host}:{port}/x"),
            "GET",
        )
        .await;
        if good {
            assert_eq!(got.unwrap().1, b"ok", "{host}");
        } else {
            assert_eq!(kind(got), "tls", "{host}");
        }
        assert_eq!(task.join().unwrap(), [good], "{host}");
    }
}

#[tokio::test]
async fn a_large_upload_over_tls_arrives_whole_at_a_slow_reader() {
    let tls = acceptor(certificate!("loopback.pem"));
    let (port, task) = server(1, move |_, stream| {
        let mut stream = tls.accept(stream).unwrap();
        thread::sleep(Duration::from_millis(100));
        let request = read_request(&mut stream);
        stream.write_all(OK).unwrap();
        request.split_once("\r\n\r\n").unwrap().1.len()
    });
    let upload = Request::post(format!("https://127.0.0.1:{port}/x")).body(vec![b'a'; 8 << 20]);
    let client = Client::new(trusting(certificate!("ca.pem")));
    let response = client.send(&upload).await.unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(task.join().unwrap(), [8 << 20]);
}

#[tokio::test]
async fn a_proxy_from_the_environment_carries_both_kinds_of_request() {
    let tls = acceptor(certificate!("localhost.pem"));
    let (port, task) = server(2, move |n, stream| {
        let request = read_request(stream);
        if n == 0 {
            stream.write_all(OK).unwrap();
        } else {
            stream
                .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                .unwrap();
            let mut inner = tls.accept(stream).unwrap();
            read_request(&mut inner);
            inner.write_all(OK).unwrap();
        }
        request
    });
    let proxy = format!("user:p%40ss@127.0.0.1:{port}");
    let mut client = Client::new(trusting(certificate!("ca.pem")));
    client.proxies = Arc::new(Proxies::of_values(
        proxy.clone(),
        proxy,
        String::new(),
        "example.com".into(),
    ));
    for url in ["http://elsewhere.test/a?b=1", "https://localhost/a"] {
        assert_eq!(get(&client, url.into(), "GET").await.unwrap().1, b"ok");
    }
    let seen = task.join().unwrap();
    assert!(
        seen[0].starts_with("GET http://elsewhere.test/a?b=1 HTTP/1.1\r\nhost: elsewhere.test\r\n")
    );
    assert!(seen[1].starts_with("CONNECT localhost:443 HTTP/1.1\r\n"));
    for request in seen {
        assert!(
            request.contains("proxy-authorization: Basic dXNlcjpwQHNz\r\n"),
            "{request}"
        );
    }
}

#[test]
fn a_blocking_client_keeps_its_connection_and_may_be_dropped_anywhere() {
    let (port, task) = server(1, |_, stream| {
        for _ in 0..3 {
            read_request(stream);
            stream.write_all(OK).unwrap();
        }
    });
    let client = Blocking::new(keeping());
    let ask = |client: &Blocking| client.send(&Request::get(url(port)), 10).unwrap().body;
    assert_eq!(ask(&client), b"ok");
    assert_eq!(ask(&client.clone()), b"ok");
    thread::scope(|scope| {
        scope.spawn(|| assert_eq!(ask(&client), b"ok"));
    });
    task.join().unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async move { drop(client) });
}

#[tokio::test]
async fn endless_1xx_is_refused_without_waiting_for_a_timeout() {
    let (port, task) = server(1, |_, stream| {
        read_request(stream);
        let chunk = b"HTTP/1.1 100 Continue\r\n\r\n".repeat(32);
        let _ = stream.write_all(&chunk);
    });
    let client = Client::default();
    let got = tokio::time::timeout(
        Duration::from_secs(2),
        client.send(&Request::get(url(port))),
    )
    .await
    .expect("endless 1xx must not hang");
    assert_eq!(kind(got.map(|_| ())), "answer");
    task.join().unwrap();
}

#[tokio::test]
async fn status_204_with_a_body_never_poisons_a_kept_connection() {
    let (port, task) = server(1, |_, stream| {
        read_request(stream);
        let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 43\r\n\r\n");
        thread::sleep(Duration::from_millis(5));
        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nEVIL");
    });
    let client = Client::new(keeping());
    assert_eq!(kind(get(&client, url(port), "GET").await), "answer");
    assert!(client.pool.lock().unwrap().is_empty());
    task.join().unwrap();
}

#[tokio::test]
async fn an_upgrade_does_not_also_ask_to_close() {
    let client = Client::default();
    let (port, task) = server(1, |_, stream| {
        let req = read_request(stream);
        stream
            .write_all(b"HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\n\r\n")
            .unwrap();
        req
    });
    let upgrade = Request::get(url(port))
        .header("connection", "Upgrade")
        .header("upgrade", "websocket");
    let response = client.send(&upgrade).await.unwrap();
    assert_eq!(response.status(), 101);
    let sent = task.join().unwrap()[0].to_ascii_lowercase();
    assert!(sent.contains("connection: upgrade\r\n"), "{sent}");
    assert!(!sent.contains("connection: close\r\n"), "{sent}");
}
