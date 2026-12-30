use super::*;
use crate::message::tests::Random;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Answers with the path and how reading the body went. `/leave` does not read it, `/slow`
/// takes its time.
async fn echo(request: &mut Request) -> Response {
    let path = request.head.path().to_owned();
    let said = match path.as_str() {
        "/leave" => "left".to_owned(),
        _ => match request.body(64).await {
            Ok(body) => body.len().to_string(),
            Err(error) => format!("{error:?}"),
        },
    };
    if path == "/slow" {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    Response::text(200, format!("{path} {said}"))
}

struct Server {
    address: std::net::SocketAddr,
    stop: tokio::sync::oneshot::Sender<()>,
    ended: tokio::task::JoinHandle<()>,
}

async fn start() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let ended = tokio::spawn(serve(
        listener,
        async move {
            let _ = stopped.await;
        },
        |request| Box::pin(echo(request)),
    ));
    Server {
        address,
        stop,
        ended,
    }
}

impl Server {
    async fn connect(&self, sent: &str) -> TcpStream {
        let mut stream = TcpStream::connect(self.address).await.unwrap();
        stream.write_all(sent.as_bytes()).await.unwrap();
        stream
    }
}

/// Everything until the server closes. A server that never does fails the test.
async fn rest(stream: &mut TcpStream) -> String {
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut out))
        .await
        .expect("the connection stayed open");
    String::from_utf8_lossy(&out).into_owned()
}

/// The status and body of each response in `out`.
fn answers(mut out: &str) -> Vec<(u16, String)> {
    let mut all = Vec::new();
    while let Some((head, after)) = out.split_once("\r\n\r\n") {
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .map_or(0, |length| length.parse().unwrap());
        all.push((status, after[..length].to_owned()));
        out = &after[length..];
    }
    all
}

fn post(path: &str, body: &str) -> String {
    let length = body.len();
    format!("POST {path} HTTP/1.1\r\nHost: a\r\nContent-Length: {length}\r\n\r\n{body}")
}

fn last(path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")
}

#[tokio::test]
async fn requests_follow_each_other_and_no_body_is_taken_for_the_next() {
    let server = start().await;
    let inner = "GET /smuggled HTTP/1.1\r\nHost: a\r\n\r\n";
    let chunked = format!(
        "POST /c HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{inner}\r\n0\r\n\r\n",
        inner.len()
    );
    // Read, not read, refused as too large: the next request is the one after the body.
    let large = inner.repeat(3);
    for (first, said) in [
        (post("/a", inner), format!("/a {}", inner.len())),
        (chunked, format!("/c {}", inner.len())),
        (post("/leave", inner), "/leave left".to_owned()),
        (post("/large", &large), "/large TooLarge".to_owned()),
    ] {
        let mut stream = server.connect(&(first + &last("/next"))).await;
        assert_eq!(
            answers(&rest(&mut stream).await),
            [(200, said), (200, "/next 0".to_owned())]
        );
    }
    // A body that was not read and is still on its way ends the connection instead.
    let whole = post("/leave", inner);
    let mut stream = server.connect(&whole[..whole.len() - 5]).await;
    let out = rest(&mut stream).await;
    assert!(out.contains("connection: close\r\n"), "{out}");
    assert_eq!(answers(&out), [(200, "/leave left".to_owned())]);
}

#[tokio::test]
async fn random_pipelines_never_answer_what_was_only_a_body() {
    let server = start().await;
    let mut random = Random(42);
    for round in 0..600 {
        let mut sent = String::new();
        for _ in 0..1 + random.below(4) {
            let body = "GET /smuggled HTTP/1.1\r\nHost: a\r\n\r\n".repeat(random.below(4));
            let path = ["/a", "/leave"][random.below(2)];
            let chunk = format!(
                "POST {path} HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{body}\r\n0\r\n\r\n",
                body.len()
            );
            let plain = post(path, &body);
            let chunked = !body.is_empty() && random.below(2) == 0;
            sent.push_str(if chunked { &chunk } else { &plain });
        }
        let mutated = round % 2 == 1;
        if mutated {
            // Only the framing is broken: the bodies stay what they are.
            let at = sent.find("\r\n\r\n").unwrap();
            let head = String::from_utf8_lossy(&random.mutate(sent[..at].as_bytes())).into_owned();
            sent.replace_range(..at, &head);
        }
        let mut stream = TcpStream::connect(server.address).await.unwrap();
        let cut = random.below(sent.len());
        let _ = stream.write_all(&sent.as_bytes()[..cut]).await;
        tokio::task::yield_now().await;
        let _ = stream.write_all(&sent.as_bytes()[cut..]).await;
        let _ = stream.shutdown().await;
        let out = rest(&mut stream).await;
        // A length that was changed can move where a request starts; what is left is then not
        // one, as the body's own requests only start where a body does.
        if !mutated {
            assert!(
                !out.contains("/smuggled"),
                "round {round}: {sent:?} {out:?}"
            );
        }
    }
}

#[tokio::test]
async fn what_is_not_a_request_is_answered_and_closed() {
    let server = start().await;
    for (sent, status) in [
        ("hello\r\n\r\n".to_owned(), 400),
        ("GET /\r\n".to_owned(), 400),
        ("GET / HTTP/1.1\r\n\r\n".to_owned(), 400),
        (
            format!("GET / HTTP/1.1\r\n{}\r\n", "A: b\r\n".repeat(101)),
            431,
        ),
        (format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(70_000)), 414),
    ] {
        let mut stream = server.connect(&(sent + &last("/next"))).await;
        let out = rest(&mut stream).await;
        assert_eq!(answers(&out), [(status, String::new())], "{out}");
        assert!(out.contains("connection: close"), "{out}");
    }
}

#[tokio::test]
async fn head_has_no_body_and_each_version_says_what_it_keeps() {
    let server = start().await;
    let mut stream = server
        .connect("HEAD /h HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")
        .await;
    let out = rest(&mut stream).await;
    assert!(out.ends_with("GMT\r\n\r\n"), "{out}");
    assert!(
        out.contains("content-length: 4\r\nconnection: close\r\n"),
        "{out}"
    );
    for last in ["", "Connection: keep-alive, close\r\n"] {
        let old = format!(
            "GET /o HTTP/1.0\r\nConnection: keep-alive\r\n\r\nGET /p HTTP/1.0\r\n{last}\r\n"
        );
        let out = rest(&mut server.connect(&old).await).await;
        assert!(out.starts_with("HTTP/1.0 200 OK\r\n"), "{out}");
        assert_eq!(out.matches("connection: keep-alive").count(), 1, "{out}");
        assert_eq!(answers(&out).len(), 2);
    }
}

#[tokio::test]
async fn a_client_that_waits_is_told_to_send_its_body() {
    let server = start().await;
    let head = "POST /e HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\n";
    let mut stream = server.connect(head).await;
    let mut go = [0; 25];
    stream.read_exact(&mut go).await.unwrap();
    assert_eq!(&go, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream.write_all(b"hi").await.unwrap();
    stream.write_all(last("/next").as_bytes()).await.unwrap();
    assert_eq!(
        answers(&rest(&mut stream).await)[0],
        (200, "/e 2".to_owned())
    );
}

#[tokio::test(start_paused = true)]
async fn a_head_that_does_not_end_is_dropped_but_a_quiet_connection_is_not() {
    let server = start().await;
    let mut quiet = server.connect("").await;
    let mut slow = server.connect("GET / HTTP/1.1\r\n").await;
    let started = tokio::time::Instant::now();
    let mut out = Vec::new();
    slow.read_to_end(&mut out).await.unwrap();
    assert!(out.is_empty());
    assert!(started.elapsed() >= HEAD_TIME);
    // The clock jumps ahead whenever everything waits, so this is long after `HEAD_TIME`.
    tokio::time::sleep(HEAD_TIME * 3).await;
    quiet.write_all(last("/q").as_bytes()).await.unwrap();
    let mut out = String::new();
    quiet.read_to_string(&mut out).await.unwrap();
    assert_eq!(answers(&out), [(200, "/q 0".to_owned())]);
}

#[tokio::test]
async fn a_stop_ends_what_waits_and_finishes_what_is_being_answered() {
    let server = start().await;
    let mut idle = server.connect("").await;
    let mut half = server.connect("GET / HT").await;
    let mut upload = server
        .connect(
            "POST /e HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\nx",
        )
        .await;
    upload.read_exact(&mut [0; 25]).await.unwrap();
    let mut finishing = server
        .connect(
            "POST /f HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\nExpect: 100-continue\r\n\r\nx",
        )
        .await;
    finishing.read_exact(&mut [0; 25]).await.unwrap();
    let mut busy = server
        .connect(&(post("/slow", "x") + &last("/never")))
        .await;
    let mut kept = server.connect("").await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    server.stop.send(()).unwrap();
    kept.write_all(post("/kept", "x").as_bytes()).await.unwrap();
    let answer = rest(&mut kept).await;
    assert!(answer.contains("connection: close"), "{answer}");
    assert_eq!(answers(&answer), [(200, "/kept 1".to_owned())]);
    finishing.write_all(b"y").await.unwrap();
    assert_eq!(
        answers(&rest(&mut finishing).await),
        [(200, "/f 2".to_owned())]
    );
    assert_eq!(
        answers(&rest(&mut busy).await),
        [(200, "/slow 1".to_owned())]
    );
    assert_eq!(rest(&mut idle).await, "");
    assert_eq!(rest(&mut half).await, "");
    tokio::time::timeout(Duration::from_secs(1), server.ended)
        .await
        .expect("stop waited for an unfinished upload")
        .unwrap();
    assert!(TcpStream::connect(server.address).await.is_err());
}

#[tokio::test]
async fn dropping_the_server_frees_its_port_and_ends_its_connections() {
    let server = start().await;
    let mut idle = server.connect("").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    server.ended.abort();
    assert!(server.ended.await.unwrap_err().is_cancelled());
    TcpListener::bind(server.address).await.unwrap();
    assert_eq!(rest(&mut idle).await, "");
}

#[tokio::test]
async fn clients_that_vanish_leave_nothing_behind() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let held = Arc::new(());
    let (holds, open) = (held.clone(), Arc::new(AtomicUsize::new(0)));
    let counter = open.clone();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let ended = tokio::spawn(serve(
        listener,
        async move {
            let _ = stopped.await;
        },
        move |request| {
            let _ = &holds;
            counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(echo(request))
        },
    ));
    for _ in 0..50 {
        for sent in ["GET /", &post("/a", "body")[..40], &post("/a", "body")] {
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream.write_all(sent.as_bytes()).await.unwrap();
        }
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    stop.send(()).unwrap();
    // `serve` ends only when every connection has.
    tokio::time::timeout(Duration::from_secs(5), ended)
        .await
        .unwrap()
        .unwrap();
    assert!(open.load(Ordering::SeqCst) > 0);
    assert_eq!(Arc::strong_count(&held), 1);
}

#[tokio::test]
async fn an_early_answer_finishes_before_the_upload_ends() {
    let server = start().await;
    let mut stream = server
        .connect("POST /leave HTTP/1.1\r\nHost: a\r\nContent-Length: 4194304\r\n\r\n")
        .await;
    assert_eq!(
        answers(&rest(&mut stream).await),
        [(200, "/leave left".to_owned())]
    );
    stream.write_all(&vec![0; 4194304]).await.unwrap();
    stream.shutdown().await.unwrap();
}

#[tokio::test]
async fn oversized_content_length_is_refused_before_100_continue() {
    let server = start().await;
    let head =
        "POST /big HTTP/1.1\r\nHost: a\r\nContent-Length: 1000\r\nExpect: 100-continue\r\n\r\n";
    let mut stream = server.connect(head).await;
    let out = rest(&mut stream).await;
    assert!(!out.contains("100 Continue"), "{out}");
    assert_eq!(answers(&out), [(200, "/big TooLarge".to_owned())]);
}

#[tokio::test]
async fn slow_and_trickle_bodies_time_out() {
    let server = start().await;
    let head = |path| format!("POST {path} HTTP/1.1\r\nHost: a\r\nContent-Length: 60\r\n\r\na");
    let stalled = async {
        let mut stream = server.connect(&head("/s")).await;
        assert_eq!(
            answers(&rest(&mut stream).await),
            [(200, "/s Broken".to_owned())]
        );
    };
    // Never quiet for long, but the whole body would take a minute.
    let trickle = async {
        let mut stream = server.connect(&head("/t")).await;
        let (mut reader, mut writer) = stream.split();
        let mut out = String::new();
        tokio::select! {
            read = reader.read_to_string(&mut out) => { read.unwrap(); }
            () = async {
                while writer.write_all(b"a").await.is_ok() {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                std::future::pending().await
            } => {}
        }
        assert_eq!(answers(&out), [(200, "/t Broken".to_owned())]);
    };
    tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(stalled, trickle)
    })
    .await
    .expect("a slow body was waited for");
}

#[tokio::test]
async fn a_non_reading_client_does_not_hang_stop_or_leak_tasks() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let held = Arc::new(());
    let holds = held.clone();
    let payload = Arc::new(vec![b'X'; 512 * 1024]);
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let ended = tokio::spawn(serve(
        listener,
        async move {
            let _ = stopped.await;
        },
        move |_| {
            let _ = &holds;
            let payload = payload.clone();
            Box::pin(async move {
                Response::new(200).body("application/octet-stream", (*payload).clone())
            })
        },
    ));
    let mut client = TcpStream::connect(address).await.unwrap();
    // Fill TCP send buffer and refuse to read.
    let reqs = "GET /big HTTP/1.1\r\nHost: a\r\n\r\n".repeat(40);
    client.write_all(reqs.as_bytes()).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(3), ended)
        .await
        .expect("non-reading client hung serve() stop")
        .unwrap();
    assert_eq!(Arc::strong_count(&held), 1);
    drop(client);
}

#[tokio::test]
async fn status_204_sends_neither_content_length_nor_body() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let ended = tokio::spawn(serve(
        listener,
        async move {
            let _ = stopped.await;
        },
        |_| Box::pin(async { Response::text(204, "must-not-be-sent") }),
    ));
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    let out = rest(&mut stream).await;
    assert!(out.starts_with("HTTP/1.1 204 "), "{out}");
    assert!(
        !out.to_ascii_lowercase().contains("content-length:"),
        "{out}"
    );
    assert!(!out.contains("must-not-be-sent"), "{out}");
    stop.send(()).unwrap();
    ended.await.unwrap();
}

#[tokio::test]
async fn a_slow_client_gets_a_large_answer_whole() {
    const SIZE: usize = 32 * 1024 * 1024;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(serve(listener, std::future::pending(), |_| {
        Box::pin(async { Response::new(200).body("application/octet-stream", vec![b'X'; SIZE]) })
    }));
    let mut client = TcpStream::connect(address).await.unwrap();
    client
        .write_all(b"GET / HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    // Longer than IO_TIME in all, but never that long without taking anything.
    let mut piece = vec![0; 2 * 1024 * 1024];
    let mut got = 0;
    for _ in 0..5 {
        got += client.read_exact(&mut piece).await.unwrap();
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    let mut left = Vec::new();
    got += client.read_to_end(&mut left).await.unwrap();
    assert!(got > SIZE, "{got}");
}

async fn start_limited(limits: Limits) -> (std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let serving = serve_limited(listener, limits, std::future::pending(), |request| {
        Box::pin(echo(request))
    });
    (address, tokio::spawn(serving))
}

/// The status of one request on a new connection, which is kept; none if it was closed.
async fn ask(address: std::net::SocketAddr) -> (TcpStream, Option<u16>) {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let request = b"GET /a HTTP/1.1\r\nHost: a\r\n\r\n";
    let _ = stream.write_all(request).await;
    let mut out = [0; 512];
    let read = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut out))
        .await
        .expect("neither answered nor closed");
    let status = match read {
        Ok(n) if n > 0 => answers(&String::from_utf8_lossy(&out[..n]))
            .first()
            .map(|a| a.0),
        _ => None,
    };
    (stream, status)
}

#[tokio::test]
async fn connections_are_capped_in_all_and_for_each_address() {
    for (connections, per_address) in [(2, 9), (9, 2)] {
        let limits = Limits {
            connections,
            per_address,
            idle: None,
        };
        let (address, server) = start_limited(limits).await;
        let first = ask(address).await;
        let second = ask(address).await;
        assert_eq!((first.1, second.1), (Some(200), Some(200)));
        assert_eq!(ask(address).await.1, None, "{limits:?}");

        // A connection that ends gives its place back.
        drop(first);
        let freed = async {
            while ask(address).await.1.is_none() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), freed)
            .await
            .expect("no place was freed");
        server.abort();
    }
}

#[tokio::test]
async fn a_connection_that_asks_for_nothing_is_closed() {
    let limits = Limits {
        idle: Some(Duration::from_millis(200)),
        ..Limits::NONE
    };
    let (address, server) = start_limited(limits).await;
    let mut silent = TcpStream::connect(address).await.unwrap();
    assert_eq!(rest(&mut silent).await, "");
    let (mut answered, status) = ask(address).await;
    assert_eq!(status, Some(200));
    assert_eq!(rest(&mut answered).await, "");
    server.abort();
}

#[tokio::test]
async fn a_switched_connection_belongs_to_what_took_it_until_the_server_stops() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let serving = serve(
        listener,
        async move {
            let _ = stopped.await;
        },
        |_| {
            Box::pin(async {
                let answer = "HTTP/1.1 101 Switching Protocols\r\n\r\n".to_owned();
                Response::switch(answer, |mut stream, early| async move {
                    let _ = stream.write_all(&early).await;
                    let _ = tokio::io::copy(&mut tokio::io::empty(), &mut stream).await;
                    let mut byte = [0];
                    while stream.read_exact(&mut byte).await.is_ok() {
                        let _ = stream.write_all(&byte).await;
                    }
                })
            })
        },
    );
    let ended = tokio::spawn(serving);
    let mut late = TcpStream::connect(address).await.unwrap();
    let mut stream = TcpStream::connect(address).await.unwrap();
    // What follows the head in one piece is the new protocol's.
    stream
        .write_all(b"GET /a HTTP/1.1\r\nHost: a\r\n\r\nearly")
        .await
        .unwrap();
    let mut said = vec![0; "HTTP/1.1 101 Switching Protocols\r\n\r\nearly".len()];
    stream.read_exact(&mut said).await.unwrap();
    assert!(said.ends_with(b"\r\n\r\nearly"), "{said:?}");
    stream.write_all(b"more").await.unwrap();
    let mut echoed = [0; 4];
    stream.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"more");

    stop.send(()).unwrap();
    assert_eq!(rest(&mut stream).await, "");
    late.write_all(b"GET /a HTTP/1.1\r\nHost: a\r\n\r\n")
        .await
        .unwrap();
    let answer = rest(&mut late).await;
    assert_eq!(answers(&answer), [(503, String::new())]);
    assert!(answer.contains("connection: close"), "{answer}");
    tokio::time::timeout(Duration::from_secs(5), ended)
        .await
        .expect("the stop waited for the switched connection")
        .unwrap();
}

#[test]
fn a_head_is_printed_without_what_may_hold_a_key() {
    let sent = b"GET /ws?key=secret HTTP/1.1\r\nHost: a\r\nX-API-Key: secret\r\n\r\n";
    let (head, _) = crate::request_head(sent).unwrap().unwrap();
    assert_eq!(format!("{head:?}"), "GET /ws");
}

#[tokio::test]
async fn an_oversized_chunk_is_refused_before_its_bytes_arrive() {
    let server = start().await;
    let head =
        "POST /big HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n";
    let mut stream = server.connect(head).await;
    let out = tokio::time::timeout(Duration::from_millis(500), rest(&mut stream))
        .await
        .expect("server waited for an oversized chunk");
    assert_eq!(answers(&out), [(200, "/big TooLarge".to_owned())]);
}

#[tokio::test]
async fn a_panic_in_one_request_leaves_others_and_places_intact() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let limits = Limits {
        connections: 1,
        per_address: 1,
        idle: None,
    };
    let ended = tokio::spawn(serve_limited(
        listener,
        limits,
        async move {
            let _ = stopped.await;
        },
        |request| {
            let boom = request.head.path() == "/boom";
            Box::pin(async move {
                assert!(!boom, "handler panicked");
                Response::text(200, "ok")
            })
        },
    ));
    let mut broken = TcpStream::connect(address).await.unwrap();
    broken
        .write_all(b"GET /boom HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    assert_eq!(rest(&mut broken).await, "");

    // The single place must be returned even after the panic.
    let recovered = async {
        loop {
            if let (_, Some(200)) = ask(address).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(2), recovered)
        .await
        .expect("place leaked after handler panic");
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(2), ended)
        .await
        .expect("serve_limited hung after handler panic")
        .unwrap();
}

#[tokio::test]
async fn a_trickle_reader_does_not_hold_a_response_past_its_rate() {
    let (mut client, mut server) = tokio::io::duplex(16);
    let (_tx, stop) = watch::channel(());
    let reader = tokio::spawn(async move {
        let mut byte = [0u8; 1];
        while client.read_exact(&mut byte).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
    let payload = vec![b'X'; 2048];
    let finished =
        tokio::time::timeout(Duration::from_secs(6), write(&mut server, &payload, &stop))
            .await
            .expect("trickle reader held write() indefinitely");
    assert!(!finished);
    reader.abort();
}

#[test]
fn ipv6_addresses_in_one_prefix_share_a_bucket_and_mapped_ipv4_unwraps() {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    let a: IpAddr = "2001:db8:1:2::1".parse().unwrap();
    let b: IpAddr = "2001:db8:1:2:ffff::9".parse().unwrap();
    let other: IpAddr = "2001:db8:1:3::1".parse().unwrap();
    assert_eq!(address_bucket(a), address_bucket(b));
    assert_ne!(address_bucket(a), address_bucket(other));
    let v4 = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    let mapped = IpAddr::V6(Ipv6Addr::new(0, 0, 0, 0, 0, 0xffff, 0xc000, 0x0201));
    assert_eq!(address_bucket(mapped), v4);
}
