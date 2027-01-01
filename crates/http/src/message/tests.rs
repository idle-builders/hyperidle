use super::*;

/// Numbers that look random and are the same on every run.
pub(crate) struct Random(pub u64);

impl Random {
    pub(crate) fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n as u64) as usize
    }

    /// Bytes that mean something to HTTP, mostly.
    pub(crate) fn bytes(&mut self, max: usize) -> Vec<u8> {
        const WORDS: &[&[u8]] = &[
            b"\r\n",
            b"\r",
            b"\n",
            b":",
            b" ",
            b";",
            b",",
            b"0",
            b"1",
            b"a",
            b"f",
            b"ffffffffffffffff",
            b"GET ",
            b"/",
            b" HTTP/1.1",
            b"Host",
            b"Content-Length",
            b"Transfer-Encoding",
            b"chunked",
            b"0\r\n\r\n",
            b"\t",
            b"\0",
            b"\xff",
        ];
        let mut out = Vec::new();
        for _ in 0..self.below(max) {
            out.extend_from_slice(WORDS[self.below(WORDS.len())]);
        }
        out
    }

    /// `input` with a few places cut out, doubled or overwritten.
    pub(crate) fn mutate(&mut self, input: &[u8]) -> Vec<u8> {
        let mut out = input.to_vec();
        for _ in 0..1 + self.below(4) {
            let at = self.below(out.len() + 1);
            let end = (at + self.below(8)).min(out.len());
            match self.below(3) {
                0 => drop(out.drain(at..end)),
                1 => {
                    let part = out[at..end].to_vec();
                    drop(out.splice(at..at, part));
                }
                _ => drop(out.splice(at..end, self.bytes(4))),
            }
        }
        out
    }
}

/// What a reader that gets `input` in pieces of at most `piece` bytes makes of a body: its
/// bytes, how much of the input it took, and how it ended.
fn feed(
    framing: Framing,
    input: &[u8],
    mut piece: impl FnMut() -> usize,
) -> (Vec<u8>, usize, Result<bool, Bad>) {
    let mut decoder = Decoder::new(framing);
    let (mut body, mut taken, mut arrived) = (Vec::new(), 0, 0);
    loop {
        match decoder.decode(&input[taken..arrived]) {
            Err(bad) => return (body, taken, Err(bad)),
            Ok((0, _)) if decoder.done() || arrived == input.len() => {
                return (body, taken, Ok(decoder.done()));
            }
            Ok((0, _)) => arrived = (arrived + piece()).min(input.len()),
            Ok((used, data)) => {
                assert!(used <= arrived - taken && data.len() <= used);
                body.extend_from_slice(data);
                taken += used;
            }
        }
    }
}

fn head(text: &str) -> Result<Framing, Bad> {
    let (head, length) = request_head(text.as_bytes())?.expect("a whole head");
    assert_eq!(length, text.len());
    head.framing()
}

#[test]
fn framing_is_refused_where_two_readers_could_differ() {
    let syntax = Err(Bad::Syntax);
    for (version, fields, expected) in [
        ("1.1", "Host: a\r\n", Ok(Framing::Length(0))),
        ("1.0", "", Ok(Framing::Length(0))),
        ("1.1", "", syntax),
        ("1.1", "Host: a\r\nHost: a\r\n", syntax),
        ("1.0", "Host: a\r\nHost: b\r\n", syntax),
        (
            "1.1",
            "Host: a\r\nContent-Length: 7\r\n",
            Ok(Framing::Length(7)),
        ),
        (
            "1.1",
            "Host: a\r\nContent-Length: 7\r\nContent-Length: 7\r\n",
            syntax,
        ),
        ("1.1", "Host: a\r\nContent-Length: 7, 7\r\n", syntax),
        ("1.1", "Host: a\r\nContent-Length: +7\r\n", syntax),
        ("1.1", "Host: a\r\nContent-Length: \r\n", syntax),
        (
            "1.1",
            "Host: a\r\nContent-Length: 99999999999999999999\r\n",
            syntax,
        ),
        (
            "1.1",
            "Host: a\r\nTransfer-Encoding: Chunked\r\n",
            Ok(Framing::Chunked),
        ),
        (
            "1.1",
            "Host: a\r\nTransfer-Encoding: gzip, chunked\r\n",
            syntax,
        ),
        (
            "1.1",
            "Host: a\r\nTransfer-Encoding: chunked, gzip\r\n",
            syntax,
        ),
        (
            "1.1",
            "Host: a\r\nTransfer-Encoding: chunked\r\nTransfer-Encoding: chunked\r\n",
            syntax,
        ),
        (
            "1.1",
            "Host: a\r\nTransfer-Encoding: chunked\r\nContent-Length: 7\r\n",
            syntax,
        ),
        ("1.0", "Transfer-Encoding: chunked\r\n", syntax),
        ("1.1", "Host : a\r\n", syntax),
        ("1.1", "Host: a\r\nX: 1\r\n 2\r\n", syntax),
    ] {
        let text = format!("POST / HTTP/{version}\r\n{fields}\r\n");
        assert_eq!(head(&text), expected, "{text:?}");
    }
}

#[test]
fn a_head_that_is_too_much_is_named() {
    let fields = |n| format!("GET / HTTP/1.1\r\n{}\r\n", "A: b\r\n".repeat(n));
    assert!(request_head(fields(100).as_bytes()).unwrap().is_some());
    assert_eq!(request_head(fields(101).as_bytes()), Err(Bad::TooLarge));
    let value = "a".repeat(MAX_HEAD);
    let long = format!("GET / HTTP/1.1\r\nA: {value}\r\n\r\n");
    assert_eq!(request_head(long.as_bytes()), Err(Bad::TooLarge));
    assert_eq!(
        request_head(&long.as_bytes()[..MAX_HEAD]),
        Err(Bad::TooLarge)
    );
    let target = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(MAX_TARGET));
    assert_eq!(request_head(target.as_bytes()), Err(Bad::Target));
    assert_eq!(request_head(b"GET a/b HTTP/1.1\r\n\r\n"), Err(Bad::Syntax));
}

#[test]
fn every_split_of_a_head_waits_for_the_rest() {
    let text = b"POST /a?b=1 HTTP/1.1\r\nHost: a\r\nContent-Length: 2\r\n\r\nhi";
    let (whole, length) = request_head(text).unwrap().unwrap();
    assert_eq!(length, text.len() - 2);
    assert_eq!((whole.path(), whole.query()), ("/a", Some("b=1")));
    for end in 0..length {
        assert_eq!(request_head(&text[..end]), Ok(None), "{end}");
    }
}

#[test]
fn a_target_that_names_the_server_has_the_same_path() {
    for (target, path) in [
        ("/a/b?c#d", "/a/b"),
        ("/a#d", "/a"),
        ("http://host:1/a?b=http://c/d", "/a"),
        ("http://host", "/"),
        ("/a://b", "/a://b"),
        ("*", "*"),
    ] {
        let head = Head {
            target: target.into(),
            ..Head::default()
        };
        assert_eq!(head.path(), path, "{target}");
    }
}

#[test]
fn a_body_is_taken_whole_in_any_pieces_and_nothing_after_it() {
    let chunked = b"4;x=y\r\nWiki\r\n1 \r\np\r\n0\r\nTrailer: 1\r\n\r\n";
    for (framing, encoded, body) in [
        (Framing::Length(0), &b""[..], &b""[..]),
        (Framing::Length(5), b"hello", b"hello"),
        (Framing::Chunked, chunked, b"Wikip"),
    ] {
        let mut input = encoded.to_vec();
        input.extend_from_slice(b"GET /next HTTP/1.1\r\n\r\n");
        for size in 1..=input.len() {
            assert_eq!(
                feed(framing, &input, || size),
                (body.to_vec(), encoded.len(), Ok(true)),
                "pieces of {size}"
            );
        }
    }
}

#[test]
fn broken_chunks_are_refused() {
    for input in [
        &b"\r\n\r\n"[..],
        b";a\r\n\r\n",
        b"z\r\n",
        b"1\n",
        b"1;a\nb\r\n",
        b"1\r\nab\r\n",
        b"1\r\na\n0\r\n\r\n",
        b"fffffffffffffffff\r\n",
        b"0\r\nA: b\n\r\n",
        b"0\r\n0\r\n\r\n",
    ] {
        assert_eq!(
            feed(Framing::Chunked, input, || 1).2,
            Err(Bad::Syntax),
            "{input:?}"
        );
    }
    let endless = vec![b'a'; MAX_LINE];
    for start in [&b"1;"[..], b"0\r\nA:"] {
        let input = [start, &endless].concat();
        assert_eq!(feed(Framing::Chunked, &input, || 999).2, Err(Bad::Syntax));
    }
}

#[test]
fn random_and_mutated_bytes_never_panic_and_read_the_same_in_any_pieces() {
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    let head = b"POST /a HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: chunked\r\n\r\n";
    let body = b"4;x\r\nWiki\r\n5\r\npedia\r\n0\r\nA: b\r\n\r\n";
    for round in 0..20_000 {
        let text = match round % 2 {
            0 => random.mutate(head),
            _ => random.bytes(40),
        };
        if let Ok(Some((head, length))) = request_head(&text) {
            assert!(length <= text.len());
            let _ = (
                head.path(),
                head.query(),
                head.headers.keep_alive(head.http11),
                head.framing(),
            );
            // The same head, and no other, comes out of more bytes.
            let more = [&text[..], b"xx"].concat();
            assert_eq!(request_head(&more), Ok(Some((head, length))));
        }
        let (framing, input) = match round % 3 {
            0 => (Framing::Chunked, random.mutate(body)),
            1 => (Framing::Chunked, random.bytes(30)),
            _ => (Framing::Length(random.below(40) as u64), random.bytes(20)),
        };
        let whole = feed(framing, &input, || input.len());
        let pieces = feed(framing, &input, || 1 + random.below(7));
        assert_eq!(pieces, whole, "round {round}: {input:?}");
    }
}

#[test]
fn response_fields_cannot_add_lines_or_send_controls() {
    let fields = [
        ("good", "a\tb".to_owned()),
        ("bad", "a\r\nextra: x".to_owned()),
        ("bad", "a\0".to_owned()),
        ("bad", "a\x7f".to_owned()),
    ];
    let head = response_head(200, true, &fields, 0, true);
    assert!(
        head.starts_with("HTTP/1.1 200 OK\r\ngood: a\tb\r\ncontent-length: 0\r\n"),
        "{head}"
    );
}

#[test]
fn bare_lf_leading_empty_lines_and_odd_transfer_encodings_are_refused() {
    for raw in [
        &b"GET / HTTP/1.1\nHost: a\n\n"[..],
        b"GET / HTTP/1.1\r\nHost: a\r\nX-A: 1\nTransfer-Encoding: chunked\r\n\r\n",
        b"GET / HTTP/1.1\r\nHost: a\r\nX-A: 1\n\nGET /smuggled HTTP/1.1\r\nHost: a\r\n\r\n",
        b"GET / HTTP/1.1\r\nHost: a\r\n\n",
        b"\r\nGET / HTTP/1.1\r\nHost: a\r\n\r\n",
        b"\nGET / HTTP/1.1\r\nHost: a\r\n\r\n",
        // Partial bare LF is refused immediately.
        b"GET / HTTP/1.1\n",
        b"GET / HTTP/1.1\r\nHost: a\n",
    ] {
        assert_eq!(request_head(raw), Err(Bad::Syntax), "{raw:?}");
    }
    for te in [
        "chunked, chunked",
        ", chunked",
        "foo bar, chunked",
        "gzip, chunked",
    ] {
        let req = format!("POST / HTTP/1.1\r\nHost: a\r\nTransfer-Encoding: {te}\r\n\r\n");
        assert_eq!(head(&req), Err(Bad::Syntax), "{te:?}");
    }
}

#[test]
fn target_and_host_disagreements_and_malformed_targets_are_refused() {
    for raw in [
        "GET ?x=:// HTTP/1.1\r\nHost: a\r\n\r\n",
        "GET :///a HTTP/1.1\r\nHost: a\r\n\r\n",
        "GET http://user:pass@a/x HTTP/1.1\r\nHost: a\r\n\r\n",
        "GET /caf\u{00e9} HTTP/1.1\r\nHost: a\r\n\r\n",
        "GET /api/join#frag HTTP/1.1\r\nHost: a\r\n\r\n",
        &format!("{} / HTTP/1.1\r\nHost: a\r\n\r\n", "A".repeat(100)),
    ] {
        assert_eq!(request_head(raw.as_bytes()), Err(Bad::Syntax), "{raw:?}");
    }
    for raw in [
        "GET / HTTP/1.1\r\nHost: \r\n\r\n",
        "GET / HTTP/1.1\r\nHost: a b\r\n\r\n",
        "GET / HTTP/1.1\r\nHost: a/b\r\n\r\n",
        "GET / HTTP/1.1\r\nHost: a@b\r\n\r\n",
        "GET http://evil.test/x HTTP/1.1\r\nHost: localhost\r\n\r\n",
    ] {
        assert_eq!(head(raw), Err(Bad::Syntax), "{raw:?}");
    }
    // Matching absolute target and Host (case-insensitive) stays valid.
    assert_eq!(
        head("GET http://LOCALHOST:80/x HTTP/1.1\r\nHost: localhost:80\r\n\r\n"),
        Ok(Framing::Length(0))
    );
}

#[test]
fn malformed_chunk_extensions_and_trailers_and_cumulative_ext_amplification_are_refused() {
    for input in [
        &b"1;a\0b\r\nx\r\n0\r\n\r\n"[..],
        b"0\r\n: bad\r\n\r\n",
        b"0\r\n obs: fold\r\n\r\n",
        b"0\r\nName : val\r\n\r\n",
        b"0\r\nX: a\rb\r\n\r\n",
        b"0\r\nX: a\0b\r\n\r\n",
        b"0\r\nGET http://a/b HTTP/1.1\r\n\r\n",
    ] {
        assert_eq!(
            feed(Framing::Chunked, input, || 1).2,
            Err(Bad::Syntax),
            "{input:?}"
        );
    }
    // Many chunks with large extensions cannot exceed MAX_LINE cumulatively.
    let ext_chunk = format!("1;{}\r\na\r\n", "x".repeat(4000));
    let mut amp = ext_chunk.repeat(6).into_bytes();
    amp.extend_from_slice(b"0\r\n\r\n");
    assert_eq!(feed(Framing::Chunked, &amp, || 999).2, Err(Bad::Syntax));
}

#[test]
fn response_head_refuses_bad_names_framing_duplicates_and_204_content_length() {
    let fields = [
        ("ok", "1".to_owned()),
        ("bad\r\nInjected", "yes".to_owned()),
        ("bad name", "1".to_owned()),
        ("bad:name", "1".to_owned()),
        ("", "1".to_owned()),
        ("Content-Length", "999".to_owned()),
        ("Transfer-Encoding", "chunked".to_owned()),
        ("Connection", "keep-alive".to_owned()),
        ("Date", "fake".to_owned()),
    ];
    let head = response_head(200, true, &fields, 5, false);
    assert!(head.contains("ok: 1\r\n"), "{head}");
    assert!(!head.contains("Injected"), "{head}");
    assert!(!head.contains("bad"), "{head}");
    assert_eq!(
        head.to_ascii_lowercase().matches("content-length:").count(),
        1,
        "{head}"
    );
    assert!(
        !head.to_ascii_lowercase().contains("transfer-encoding:"),
        "{head}"
    );
    assert_eq!(
        head.to_ascii_lowercase().matches("connection:").count(),
        1,
        "{head}"
    );
    assert_eq!(
        head.to_ascii_lowercase().matches("date:").count(),
        1,
        "{head}"
    );

    let no_content = response_head(204, true, &[], 0, true);
    assert!(
        !no_content.to_ascii_lowercase().contains("content-length:"),
        "{no_content}"
    );
    let info = response_head(100, true, &[], 0, true);
    assert!(
        !info.to_ascii_lowercase().contains("content-length:"),
        "{info}"
    );
}

#[test]
fn answer_head_refuses_bare_lf_leading_lines_and_204_body_framing() {
    for raw in [
        &b"\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"[..],
        b"\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok",
        b"HTTP/1.1 200 OK\nContent-Length: 2\n\nok",
        b"HTTP/1.1 200 OK\r\nX: a\nContent-Length: 0\r\n\r\n",
        b"HTTP/1.1 200 OK\r\nX: a\n",
    ] {
        assert_eq!(answer_head(raw), Err(Bad::Syntax), "{raw:?}");
    }
    for (raw, ok) in [
        ("HTTP/1.1 204 No Content\r\n\r\n", true),
        ("HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n", true),
        (
            "HTTP/1.1 204 No Content\r\nContent-Length: 5\r\n\r\n",
            false,
        ),
        (
            "HTTP/1.1 204 No Content\r\nTransfer-Encoding: chunked\r\n\r\n",
            false,
        ),
        (
            "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nContent-Length: 0\r\n\r\n",
            false,
        ),
    ] {
        let (head, _) = answer_head(raw.as_bytes()).unwrap().unwrap();
        assert_eq!(
            head.framing("GET"),
            if ok {
                Ok(Some(Framing::Length(0)))
            } else {
                Err(Bad::Syntax)
            },
            "{raw:?}"
        );
    }
}
