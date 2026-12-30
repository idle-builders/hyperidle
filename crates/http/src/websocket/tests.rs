use super::*;
use std::{
    future::poll_fn,
    pin::{Pin, pin},
    task::{Context, Poll},
};
use tokio::io::{ReadBuf, duplex};

/// Everything `bytes` says to the side that `server` says it is, read `step` bytes at a time.
fn read_all(server: bool, bytes: &[u8], step: usize) -> (Vec<Message>, Option<Bad>) {
    let (mut reader, mut said) = (Reader::new(server), Vec::new());
    for mut piece in bytes.chunks(step) {
        while !piece.is_empty() {
            match reader.read(piece) {
                Ok((used, message)) => {
                    piece = &piece[used..];
                    said.extend(message);
                }
                Err(bad) => return (said, Some(bad)),
            }
        }
    }
    (said, None)
}

// RFC 6455 section 5.7: unmasked and masked text, fragments, a ping and its answer.
#[test]
fn the_examples_of_the_standard_are_read() {
    let hello = || Message::Text("Hello".into());
    let masked = [
        0x81, 0x85, 0x37, 0xfa, 0x21, 0x3d, 0x7f, 0x9f, 0x4d, 0x51, 0x58,
    ];
    let unmasked = [0x81, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f];
    let fragments = [0x01, 0x03, 0x48, 0x65, 0x6c, 0x80, 0x02, 0x6c, 0x6f];
    for (server, bytes, message) in [
        (false, &unmasked[..], hello()),
        (true, &masked, hello()),
        (false, &fragments, hello()),
        (false, &[0x89, 0x05, 0x48, 0x65, 0x6c, 0x6c, 0x6f], {
            Message::Ping(b"Hello".into())
        }),
    ] {
        assert_eq!(read_all(server, bytes, 1), (vec![message], None));
    }
    let mut out = Vec::new();
    write(&mut out, &hello(), Some([0x37, 0xfa, 0x21, 0x3d]));
    assert_eq!(out, masked);
    assert_eq!(
        accept_of(b"dGhlIHNhbXBsZSBub25jZQ=="),
        "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
    );
}

#[test]
fn every_length_form_is_written_and_read_back_in_any_pieces() {
    for length in [0, 1, 125, 126, 127, 65535, 65536, 70000] {
        for server in [false, true] {
            let message = Message::Binary((0..length).map(|i| i as u8).collect());
            let mut bytes = Vec::new();
            write(&mut bytes, &message, server.then_some([9, 8, 7, 6]));
            let head = match length {
                0..=125 => 2,
                126..=65535 => 4,
                _ => 10,
            };
            assert_eq!(bytes.len(), head + length + if server { 4 } else { 0 });
            for step in [1, 3, 13, bytes.len()] {
                let read = read_all(server, &bytes, step);
                assert_eq!(read, (vec![message.clone()], None), "{length} by {step}");
            }
        }
    }
}

#[test]
fn fragments_are_joined_with_control_frames_between() {
    // "é€" cut inside both characters, a ping and a pong between.
    let bytes = [
        &[0x01, 1, 0xc3][..],
        &[0x89, 0],
        &[0x00, 2, 0xa9, 0xe2],
        &[0x8a, 1, 7],
        &[0x80, 2, 0x82, 0xac],
        &[0x88, 5, 0x03, 0xe8, b'b', b'y', b'e'],
    ]
    .concat();
    let said = vec![
        Message::Ping(vec![]),
        Message::Pong(vec![7]),
        Message::Text("é€".into()),
        Message::Close(Some((1000, "bye".into()))),
    ];
    assert_eq!(read_all(false, &bytes, 1), (said, None));
}

#[test]
fn what_breaks_a_rule_is_refused() {
    let big = |length: u64| [&[0x82, 127][..], &length.to_be_bytes()].concat();
    let rows: Vec<(&str, Vec<u8>, Bad)> = vec![
        ("reserved bit", vec![0xc1, 0], Bad::Protocol),
        ("unknown data code", vec![0x83, 0], Bad::Protocol),
        ("unknown control code", vec![0x8b, 0], Bad::Protocol),
        (
            "masked by a server",
            vec![0x81, 0x80, 0, 0, 0, 0],
            Bad::Protocol,
        ),
        ("continuation first", vec![0x80, 0], Bad::Protocol),
        (
            "new message inside one",
            vec![0x01, 0, 0x81, 0],
            Bad::Protocol,
        ),
        ("fragmented ping", vec![0x09, 0], Bad::Protocol),
        ("long ping", vec![0x89, 126, 0, 126], Bad::Protocol),
        ("125 in two bytes", vec![0x82, 126, 0, 125], Bad::Protocol),
        ("65535 in eight bytes", big(65535), Bad::Protocol),
        ("close of one byte", vec![0x88, 1, 3], Bad::Protocol),
        ("close reason", vec![0x88, 3, 3, 0xe8, 0xff], Bad::Utf8),
        ("text", vec![0x81, 1, 0xff], Bad::Utf8),
        ("first fragment", vec![0x01, 1, 0xff], Bad::Utf8),
        ("cut character", vec![0x01, 1, 0xc3, 0x80, 0], Bad::Utf8),
        ("frame too large", big(MAX_FRAME as u64 + 1), Bad::TooLarge),
        ("length beyond memory", big(u64::MAX), Bad::TooLarge),
    ];
    for (name, bytes, bad) in rows {
        for step in [1, bytes.len()] {
            assert_eq!(read_all(false, &bytes, step), (vec![], Some(bad)), "{name}");
        }
    }
    assert_eq!(
        read_all(true, &[0x81, 0], 1),
        (vec![], Some(Bad::Protocol)),
        "unmasked by a client"
    );
    // A code that must not be sent reads as a broken rule.
    for code in [999u16, 1004, 1005, 1006, 1015, 2999, 5000] {
        let [high, low] = code.to_be_bytes();
        let said = Message::Close(Some((1002, "Protocol violation".into())));
        assert_eq!(
            read_all(false, &[0x88, 2, high, low], 1),
            (vec![said], None)
        );
    }
}

#[test]
fn a_message_of_many_frames_is_bounded() {
    let mut reader = Reader::new(false);
    let mut frame = Vec::new();
    write(&mut frame, &Message::Binary(vec![0; MAX_FRAME]), None);
    frame[0] = 0x00;
    let mut first = frame.clone();
    first[0] = 0x02;
    assert_eq!(reader.read(&first), Ok((first.len(), None)));
    for _ in 1..MAX_MESSAGE / MAX_FRAME {
        assert_eq!(reader.read(&frame), Ok((frame.len(), None)));
    }
    assert_eq!(reader.read(&[0x00, 1]), Err(Bad::TooLarge));
}

/// Takes at most `room` bytes of each write and then waits, so that a send can be cut short.
struct Narrow {
    wrote: Vec<u8>,
    room: usize,
}

impl AsyncRead for Narrow {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Poll::Pending
    }
}

impl AsyncWrite for Narrow {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let take = bytes.len().min(self.room);
        if take == 0 {
            return Poll::Pending;
        }
        self.room -= take;
        self.wrote.extend_from_slice(&bytes[..take]);
        Poll::Ready(Ok(take))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

/// Whether `work` finishes when polled once.
async fn at_once<T>(work: impl Future<Output = T>) -> bool {
    let mut work = pin!(work);
    poll_fn(|cx| Poll::Ready(work.as_mut().poll(cx).is_ready())).await
}

#[tokio::test]
async fn a_send_that_is_cut_short_is_finished_before_the_next_one() {
    let narrow = Narrow {
        wrote: Vec::new(),
        room: 3,
    };
    let mut socket = WebSocket::new(narrow, Vec::new(), true);
    let (first, second) = (
        Message::Text("first".into()),
        Message::Text("second".into()),
    );
    assert!(!at_once(socket.send(first.clone())).await);
    socket.stream.room = usize::MAX;
    socket.send(second.clone()).await.unwrap();
    let wrote = read_all(false, &socket.stream.wrote, 1);
    assert_eq!(wrote, (vec![first, second], None));
}

#[tokio::test]
async fn many_pings_wait_for_one_answer() {
    let pings: Vec<u8> = (0..3).flat_map(|i| [0x89, 1, i]).collect();
    let narrow = Narrow {
        wrote: Vec::new(),
        room: 0,
    };
    let mut socket = WebSocket::new(narrow, pings, false);
    // The first ping is told, then its answer has to go out.
    assert_eq!(socket.receive().await.unwrap(), Message::Ping(vec![0]));
    assert!(!at_once(socket.receive()).await);
    socket.stream.room = usize::MAX;
    assert_eq!(socket.receive().await.unwrap(), Message::Ping(vec![1]));
    socket.stream.room = 0;
    assert!(!at_once(socket.receive()).await);
    assert_eq!(
        socket.out.len() - socket.sent,
        7,
        "one answer is being written"
    );
    assert_eq!(socket.pong, None);
}

#[tokio::test]
async fn nothing_follows_a_goodbye() {
    let (a, mut b) = duplex(64);
    let mut socket = WebSocket::new(a, vec![0x89, 1, 7], false);
    assert_eq!(socket.receive().await.unwrap(), Message::Ping(vec![7]));
    socket.close().await.unwrap();
    drop(socket);
    let mut sent = Vec::new();
    b.read_to_end(&mut sent).await.unwrap();
    assert_eq!(read_all(true, &sent, 1), (vec![Message::Close(None)], None));
}

#[tokio::test]
async fn both_sides_open_talk_and_say_goodbye() {
    let (a, b) = duplex(64);
    let server = async {
        let (head, mut socket) = accept(b).await.unwrap();
        assert_eq!(head.target, "/x");
        assert_eq!(socket.receive().await.unwrap(), Message::Text("hi".into()));
        socket.send(Message::Ping(vec![1])).await.unwrap();
        assert_eq!(socket.receive().await.unwrap(), Message::Pong(vec![1]));
        assert_eq!(socket.receive().await.unwrap(), Message::Close(None));
        // Answers, and reads no further.
        assert!(socket.receive().await.is_err());
        assert!(socket.send(Message::Text("late".into())).await.is_err());
    };
    let client = async {
        let mut a = a;
        a.write_all(
            b"GET /x HTTP/1.1\r\nhost: h\r\nconnection: keep-alive, Upgrade\r\n\
              upgrade: WebSocket\r\nsec-websocket-version: 13\r\nsec-websocket-key: k\r\n\r\n",
        )
        .await
        .unwrap();
        let mut answer = vec![0; answer_length()];
        a.read_exact(&mut answer).await.unwrap();
        assert!(answer.starts_with(b"HTTP/1.1 101 "));
        let mut socket = WebSocket::new(a, Vec::new(), false);
        socket.send(Message::Text("hi".into())).await.unwrap();
        assert_eq!(socket.receive().await.unwrap(), Message::Ping(vec![1]));
        // The pong goes out on the way to the next message.
        assert!(!at_once(socket.receive()).await);
        socket.close().await.unwrap();
        assert_eq!(socket.receive().await.unwrap(), Message::Close(None));
    };
    tokio::join!(server, client);
}

fn answer_length() -> usize {
    let head = request_head(
        b"GET /x HTTP/1.1\r\nhost: h\r\nconnection: upgrade\r\nupgrade: websocket\r\n\
          sec-websocket-version: 13\r\nsec-websocket-key: k\r\n\r\n",
    );
    answer(&head.unwrap().unwrap().0).unwrap().len()
}

#[test]
fn only_a_request_for_a_websocket_is_answered_with_one() {
    let ask = |lines: &str| {
        let text = format!("GET / HTTP/1.1\r\nhost: h\r\n{lines}\r\n");
        answer(&request_head(text.as_bytes()).unwrap().unwrap().0)
    };
    let all = [
        "connection: Upgrade\r\n",
        "upgrade: websocket\r\n",
        "sec-websocket-version: 13\r\n",
        "sec-websocket-key: k\r\n",
    ];
    assert!(ask(&all.concat()).is_some());
    for missing in all {
        assert_eq!(ask(&all.concat().replace(missing, "")), None, "{missing}");
    }
    for body in ["content-length: 9\r\n", "transfer-encoding: chunked\r\n"] {
        assert_eq!(ask(&(all.concat() + body)), None, "{body}");
    }
}

#[tokio::test]
async fn the_client_takes_only_a_right_answer() {
    use tokio::net::TcpListener;
    let right = "upgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: ACCEPT\r\n";
    for (status, fields, good) in [
        ("101 Switching Protocols", right.to_owned(), true),
        (
            "101 Switching Protocols",
            right.replace("Upgrade\r", "keep-alive, Upgrade\r"),
            true,
        ),
        ("200 OK", right.to_owned(), false),
        (
            "101 Switching Protocols",
            format!("{right}sec-websocket-extensions: permessage-deflate\r\n"),
            false,
        ),
        (
            "101 Switching Protocols",
            right.replace("ACCEPT", "wrong"),
            false,
        ),
        (
            "101 Switching Protocols",
            right.replace("upgrade: websocket\r\n", ""),
            false,
        ),
        (
            "101 Switching Protocols",
            format!("{right}sec-websocket-protocol: chat\r\n"),
            false,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/p?q=1", listener.local_addr().unwrap());
        let server = async {
            let (mut tcp, _) = listener.accept().await.unwrap();
            let mut buf = Vec::new();
            let head = loop {
                if let Some((head, _)) = request_head(&buf).unwrap() {
                    break head;
                }
                assert!(tcp.read_buf(&mut buf).await.unwrap() > 0);
            };
            assert_eq!(head.target, "/p?q=1");
            assert_eq!(head.headers.all("connection").count(), 1);
            let key = head.headers.get("sec-websocket-key").unwrap();
            let fields = fields.replace("ACCEPT", &accept_of(key));
            // The first message arrives with the answer.
            let answer = [
                format!("HTTP/1.1 {status}\r\n{fields}\r\n").as_bytes(),
                &[0x81, 1, b'x'],
            ]
            .concat();
            tcp.write_all(&answer).await.unwrap();
            tcp
        };
        let client = Client::default();
        let (socket, _tcp) = tokio::join!(connect(&client, ClientRequest::get(&url)), server);
        match socket {
            Ok(mut socket) => {
                assert!(good, "{status} {fields}");
                assert_eq!(socket.receive().await.unwrap(), Message::Text("x".into()));
            }
            Err(_) => assert!(!good, "{status} {fields}"),
        }
    }
}

#[tokio::test]
async fn a_stalled_write_keeps_its_bytes_until_the_stream_accepts_them() {
    let mut socket = WebSocket::new(
        Narrow {
            wrote: vec![],
            room: 1,
        },
        vec![],
        true,
    );
    assert!(!at_once(socket.send(Message::Text("first".into()))).await);
    let pending = socket.out[socket.sent..].to_vec();
    assert!(!at_once(socket.send(Message::Text("second".into()))).await);
    assert_eq!(&socket.out[socket.sent..], pending);
}

#[tokio::test]
async fn a_peer_gets_its_close_reply_even_when_the_caller_stops_at_close() {
    let mut socket = WebSocket::new(
        Narrow {
            wrote: vec![],
            room: 1,
        },
        vec![0x88, 2, 3, 232],
        false,
    );
    assert!(!at_once(socket.receive()).await);
    socket.stream.room = usize::MAX;
    let close = Message::Close(Some((1000, String::new())));
    assert_eq!(socket.receive().await.unwrap(), close);
    assert_eq!(read_all(true, &socket.stream.wrote, 1), (vec![close], None));
}

#[tokio::test]
async fn the_room_of_a_long_opening_is_not_kept() {
    let mut opening = Vec::with_capacity(MAX_MESSAGE >> 8);
    opening.extend_from_slice(&[0x81, 1, b'x']);
    let (a, _b) = duplex(64);
    let mut socket = WebSocket::new(a, opening, false);
    assert!(socket.input.capacity() <= READ);
    assert_eq!(socket.receive().await.unwrap(), Message::Text("x".into()));
}

#[tokio::test]
async fn a_bounded_connection_takes_no_larger_message() {
    // In one frame, and in two that are each small enough.
    for frames in [vec![(0x82, 9)], vec![(0x02, 5), (0x80, 4)]] {
        let (mut client, server) = duplex(1024);
        let mut socket = WebSocket::new(server, Vec::new(), true).bounded(8);
        for (first, length) in frames {
            let mut frame = vec![first, 0x80 | length, 0, 0, 0, 0];
            frame.resize(frame.len() + usize::from(length), 1);
            client.write_all(&frame).await.unwrap();
        }
        let refused = socket.receive().await.unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::InvalidData, "{refused}");
    }
}

#[tokio::test]
async fn a_bounded_connection_gives_up_on_a_peer_that_reads_nothing() {
    let (_client, server) = duplex(16);
    let mut socket = WebSocket::new(server, Vec::new(), true).bounded(1024);
    let sending = socket.send(Message::Binary(vec![0; 1024]));
    let gave_up = tokio::time::timeout(std::time::Duration::from_secs(10), sending)
        .await
        .expect("the write had no end");
    assert_eq!(gave_up.unwrap_err().kind(), io::ErrorKind::TimedOut);
}

#[tokio::test]
async fn connect_never_follows_redirects_or_leaks_key_in_errors() {
    use tokio::net::TcpListener;
    let secret = "CANARY-WS-KEY-0123456789";
    let trap = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let trap_addr = trap.local_addr().unwrap();
    let redirector = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redir_addr = redirector.local_addr().unwrap();

    let srv = tokio::spawn(async move {
        for status in [301u16, 302, 307, 308] {
            let (mut tcp, _) = redirector.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = tcp.read(&mut buf).await;
            let resp = format!(
                "HTTP/1.1 {status} Redirect\r\nLocation: http://{trap_addr}/steal\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = tcp.write_all(resp.as_bytes()).await;
        }
    });

    let client = Client::default();
    for expected in [301u16, 302, 307, 308] {
        let req =
            ClientRequest::get(format!("ws://{redir_addr}/api/ws")).header("X-API-Key", secret);
        let err = match connect(&client, req).await {
            Ok(_) => panic!("redirect {expected} must fail"),
            Err(e) => e,
        };
        assert!(
            matches!(err, Error::Refused(code) if code == expected),
            "{err:?}"
        );
        assert!(!err.to_string().contains(secret));
        assert!(!format!("{err:?}").contains(secret));
    }
    srv.await.unwrap();
    // Trap must receive zero connections.
    let hit = tokio::time::timeout(std::time::Duration::from_millis(100), trap.accept()).await;
    assert!(hit.is_err(), "key leaked to redirect target!");

    // Odd URLs & control characters in key must fail without leaking key.
    for (url, key) in [
        ("ws://user:pass@127.0.0.1:1/api/ws", secret),
        ("ws:127.0.0.1:1/api/ws", secret),
        ("WS://127.0.0.1:1/api/ws", secret),
        ("http://127.0.0.1:1/api/ws", secret),
        ("ws://127.0.0.1:1/api/ws", "bad\r\nX-Injected: 1"),
        ("ws://127.0.0.1:1/api/ws", "bad\0key"),
    ] {
        let req = ClientRequest::get(url).header("X-API-Key", key);
        let err = match connect(&client, req).await {
            Ok(_) => panic!("expected refusal for {url:?} {key:?}"),
            Err(e) => e,
        };
        assert!(!err.to_string().contains(key));
        assert!(!format!("{err:?}").contains(key));
    }
}
