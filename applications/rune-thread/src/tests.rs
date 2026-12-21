use super::*;
use rune::{Env, Key, KeyEvent, Mods, Runtime};
use std::io::{Read, Write};
use std::net::TcpListener;

const CAPTURED_ID: &str = "5e71a247-b965-41c4-b925-2db27c3c8fb6";

fn captured_thread() -> String {
    r#"{"ok":true,"data":{"thread":{"id":"5e71a247-b965-41c4-b925-2db27c3c8fb6","hostKind":"user","hostId":"07a1cc80-8040-4a3d-a598-8908fbadf7a6","initiatorId":"07a1cc80-8040-4a3d-a598-8908fbadf7a6","members":["07a1cc80-8040-4a3d-a598-8908fbadf7a6","e6dfb019-2b6b-46fc-8103-685fc28913e9"],"title":"Field notes · Zürich","computedTitle":"Field notes · Zürich","pinned":false,"position":0,"resolvedAt":null,"deletedAt":null,"lastActiveAt":"2026-12-21T22:03:46.432Z","createdAt":"2026-12-21T22:03:46.027Z"},"members":[{"id":"07a1cc80-8040-4a3d-a598-8908fbadf7a6","name":"Mira Park","discipline":null,"isAgent":false},{"id":"e6dfb019-2b6b-46fc-8103-685fc28913e9","name":"Río Chen","discipline":null,"isAgent":true}],"messages":[{"id":"81915ce8-5d6d-49e8-ad1c-059759dfe581","threadId":"5e71a247-b965-41c4-b925-2db27c3c8fb6","senderId":"e6dfb019-2b6b-46fc-8103-685fc28913e9","type":"plain","payload":{"format":"markdown","text":"Field note 02 · Zürich → 東京 🌿"},"clientKey":"910cd9b9-0058-4d5a-b289-4759517fadc7","resolvedAt":null,"deletedAt":null,"redactedAt":null,"createdAt":"2026-12-21T22:03:46.432Z"},{"id":"d5a838bd-5153-4e74-adfe-01f63dd4a7c6","threadId":"5e71a247-b965-41c4-b925-2db27c3c8fb6","senderId":"07a1cc80-8040-4a3d-a598-8908fbadf7a6","type":"plain","payload":{"text":"Field note 01 · the blue notebook is beside the window."},"clientKey":"2f809240-6441-419f-9929-b3e8e5dab053","resolvedAt":null,"deletedAt":null,"redactedAt":null,"createdAt":"2026-12-21T22:03:46.098Z"}],"headMessageId":null,"hostTitle":null}}"#.into()
}

fn fixture() -> String {
    r#"{"ok":true,"data":{"thread":{"id":"t","title":null,"computedTitle":"Plan","deletedAt":null},
    "members":[{"id":"u","name":"Mira","isAgent":false},{"id":"a","name":"Río","isAgent":true}],
    "messages":[
    {"id":"11","threadId":"t","deletedAt":null,"redactedAt":null,"type":"future_kind","senderId":"a","payload":{"text":"secret"}},
    {"id":"10","threadId":"t","deletedAt":null,"redactedAt":null,"type":"huddle","senderId":"u","payload":{"startedAt":"now","endedAt":null,"people":[{"id":"u","joinedAt":"now","leftAt":null}],"note":"secret"}},
    {"id":"9","threadId":"t","deletedAt":null,"redactedAt":null,"type":"verdict","senderId":"u","payload":{"decision":"reject","resolvesMessageId":"6","note":"secret"}},
    {"id":"8","threadId":"t","deletedAt":null,"redactedAt":null,"type":"answer","senderId":"u","payload":{"resolvesMessageId":"7","text":"secret"}},
    {"id":"7","threadId":"t","deletedAt":null,"redactedAt":null,"type":"questionnaire","senderId":"a","payload":{"title":"secret","question":"secret","options":["secret"]}},
    {"id":"6","threadId":"t","deletedAt":null,"redactedAt":null,"type":"review","senderId":"a","payload":{"title":"secret","reasoning":["secret"]}},
    {"id":"5","threadId":"t","deletedAt":null,"redactedAt":null,"type":"plain","senderId":"u","payload":{"format":"html","text":"<script>secret</script>"}},
    {"id":"4","threadId":"t","deletedAt":"2026-12-21T22:05:00.000Z","redactedAt":null,"type":"plain","senderId":"u","payload":{"text":"secret"}},
    {"id":"3b","threadId":"t","deletedAt":null,"redactedAt":"2026-12-21T22:04:00.000Z","type":"plain","senderId":"u","payload":{"redacted":true,"redactedBy":"u","redactedAt":"2026-12-21T22:04:00.000Z","reason":"secret"}},
    {"id":"3","threadId":"t","deletedAt":null,"redactedAt":"2026-12-21T22:04:00.000Z","type":"plain","senderId":"other","payload":{"text":"secret"}},
    {"id":"2b","threadId":"t","deletedAt":null,"redactedAt":null,"type":"review","senderId":"a","payload":{"redacted":true,"title":"secret"}},
    {"id":"2","threadId":"t","deletedAt":null,"redactedAt":null,"type":"plain","senderId":"system:propagation","payload":{"redacted":true,"text":"secret"}},
    {"id":"1","threadId":"t","deletedAt":null,"redactedAt":null,"type":"plain","senderId":"u","payload":{"text":"Zürich → 東京 🌿"}}
    ]}}"#.into()
}

#[test]
fn decodes_real_server_open_thread_shape_and_empty_thread() {
    let page = decode(&captured_thread(), CAPTURED_ID).unwrap();
    assert_eq!(page.title, "Field notes · Zürich");
    assert_eq!(page.rows.len(), 2);
    assert_eq!(page.rows[0].id, "d5a838bd-5153-4e74-adfe-01f63dd4a7c6");
    assert_eq!(
        (page.rows[0].author.as_str(), page.rows[0].agent),
        ("Mira Park", false)
    );
    assert_eq!(page.rows[1].id, "81915ce8-5d6d-49e8-ad1c-059759dfe581");
    assert_eq!(
        (page.rows[1].author.as_str(), page.rows[1].agent),
        ("Río Chen", true)
    );
    assert_eq!(page.rows[1].body, "Field note 02 · Zürich → 東京 🌿");

    let empty = decode(
        r#"{"ok":true,"data":{"thread":{"id":"e","title":null,"computedTitle":"Empty","deletedAt":null},"members":[],"messages":[],"headMessageId":null,"hostTitle":null}}"#,
        "e",
    )
    .unwrap();
    assert_eq!(empty.title, "Empty");
    assert!(empty.rows.is_empty());
}

#[test]
fn only_visible_content_in_reading_order() {
    let page = decode(&fixture(), "t").unwrap();
    assert_eq!(page.title, "Plan");
    let rows = page.rows;
    assert_eq!(
        rows.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        [
            "1", "2", "2b", "3", "3b", "5", "6", "7", "8", "9", "10", "11"
        ]
    );
    assert_eq!(
        (
            rows[0].author.as_str(),
            rows[0].agent,
            rows[0].body.as_str()
        ),
        ("Mira", false, "Zürich → 東京 🌿")
    );
    assert_eq!(
        (
            rows[1].author.as_str(),
            rows[1].agent,
            rows[1].body.as_str()
        ),
        ("HyperIdle", false, "This message was removed.")
    );
    assert_eq!(
        (rows[2].agent, rows[2].body.as_str()),
        (true, "This message was removed.")
    );
    assert_eq!(
        (rows[3].author.as_str(), rows[3].body.as_str()),
        ("Someone", "This message was removed.")
    );
    assert_eq!(rows[4].body, "This message was removed.");
    assert_eq!(rows[5].body, "Embedded app · unavailable in reader");
    assert_eq!(rows[6].body, "Review · unavailable in reader");
    assert_eq!(rows[7].body, "Questions · unavailable in reader");
    assert_eq!(rows[8].body, "Response · unavailable in reader");
    assert_eq!(rows[9].body, "Response · unavailable in reader");
    assert_eq!(rows[10].body, "Huddle · unavailable in reader");
    assert_eq!(rows[11].body, "Unsupported message");
    assert!(!format!("{rows:?}").contains("secret"));
}

#[test]
fn refuses_wrong_or_invalid_responses() {
    assert_eq!(decode(&fixture(), "another"), Err(UNAVAILABLE));
    for (input, err) in [
        ("{", INVALID),
        (
            r#"{"error":"Missing or invalid API key","code":"UNAUTHORIZED"}"#,
            UNAVAILABLE,
        ),
        (
            r#"{"ok":false,"problems":[{"code":"no_person","message":"No person"}]}"#,
            UNAVAILABLE,
        ),
        (
            r#"{"ok":false,"problems":[{"code":"not_found","message":"Thread t not found"}]}"#,
            UNAVAILABLE,
        ),
        (
            r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"Gone","deletedAt":"2026-12-21T22:05:00.000Z"},"members":[],"messages":[]}}"#,
            UNAVAILABLE,
        ),
        (
            r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"NoField"},"members":[],"messages":[]}}"#,
            UNAVAILABLE,
        ),
        (
            r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"Cross","deletedAt":null},"members":[],"messages":[{"id":"1","threadId":"other","deletedAt":null,"redactedAt":null,"type":"plain","senderId":"u","payload":{"text":"leak"}}]}}"#,
            INVALID,
        ),
        (
            r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"NoDel","deletedAt":null},"members":[],"messages":[{"id":"1","threadId":"t","redactedAt":null,"type":"plain","senderId":"u","payload":{"text":"x"}}]}}"#,
            INVALID,
        ),
        (
            r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"NoRed","deletedAt":null},"members":[],"messages":[{"id":"1","threadId":"t","deletedAt":null,"type":"plain","senderId":"u","payload":{"text":"x"}}]}}"#,
            INVALID,
        ),
        (
            r#"{"ok":false,"ok":true,"data":{"thread":{"id":"t","computedTitle":"Dup","deletedAt":null},"members":[],"messages":[]}}"#,
            INVALID,
        ),
        (
            r#"{"ok":true,"data":{"thread":{"id":"t","computedTitle":"NoText","deletedAt":null},"members":[],"messages":[{"id":"1","threadId":"t","deletedAt":null,"redactedAt":null,"type":"plain","senderId":"u","payload":{}}]}}"#,
            INVALID,
        ),
    ] {
        assert_eq!(decode(input, "t"), Err(err), "input={input}");
    }
}

#[test]
fn load_enforces_status_no_redirect_size_cap_and_wire_contract() {
    let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
    let exchange = |status: &str, extra: &str, body: &[u8]| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let request = open_request(port, CAPTURED_ID, "test-key-123");
        thread::scope(|scope| {
            let result = scope.spawn(|| load(&client, &request, CAPTURED_ID));
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 4096];
            let expected = format!(r#"{{"id":"{CAPTURED_ID}"}}"#);
            while !raw.ends_with(expected.as_bytes()) {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0 && raw.len() < 8192);
                raw.extend_from_slice(&buf[..n]);
            }
            let raw = String::from_utf8(raw).unwrap();
            assert!(raw.starts_with("POST /api/actions/open_thread HTTP/1.1\r\n"));
            assert!(raw.contains("X-API-Key: test-key-123\r\n"));
            write!(
                stream,
                "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            let _ = stream.write_all(body);
            drop(stream);
            result.join().unwrap()
        })
    };
    let body = captured_thread();
    assert_eq!(
        exchange("200 OK", "", body.as_bytes()).unwrap().rows.len(),
        2
    );
    for status in [
        "401 Unauthorized",
        "403 Forbidden",
        "422 Unprocessable Entity",
    ] {
        assert_eq!(exchange(status, "", body.as_bytes()), Err(UNAVAILABLE));
    }
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let location = format!(
        "Location: http://{}/other\r\n",
        target.local_addr().unwrap()
    );
    assert_eq!(exchange("302 Found", &location, b""), Err(UNAVAILABLE));
    assert_eq!(
        target.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert_eq!(exchange("200 OK", "", &[0xff]), Err(INVALID));
    assert_eq!(
        exchange("200 OK", "", &vec![b' '; 8 * 1024 * 1024 + 1]),
        Err(INVALID)
    );
}

fn settle(rt: &mut Runtime<State>) {
    for _ in 0..60 {
        rt.frame(1. / 60.);
    }
}

fn reader() -> Runtime<State> {
    let mut page = decode(&fixture(), "t").unwrap();
    page.title = "Confidential plan title".into();
    page.rows = (0..35)
        .map(|i| Message {
            id: i.to_string(),
            author: "Mira".into(),
            agent: false,
            body: format!("Message {i} · the blue notebook is beside the window."),
        })
        .collect();
    let mut rt = Runtime::new(
        State {
            page: Ok(page),
            updates: None,
        },
        view,
        (640., 480.),
        Env::new(false, 2.),
    );
    settle(&mut rt);
    rt
}

fn append(rt: &mut Runtime<State>, id: &str) {
    rt.state.page.as_mut().unwrap().rows.push(Message {
        id: id.into(),
        author: "Río".into(),
        agent: true,
        body: "A new arrival".into(),
    });
    rt.invalidate();
    settle(rt);
}

fn select_visible_body(rt: &mut Runtime<State>, skip: Option<usize>) -> (usize, String) {
    let (idx, x, cy) = (0..35)
        .filter(|i| skip != Some(*i))
        .filter_map(|i| rt.find(&format!("body-{i}")).map(|(x, cy)| (i, x, cy)))
        .find(|(_, _, cy)| (160.0..300.0).contains(cy))
        .unwrap();
    rt.pointer_down(x, cy);
    rt.pointer_up(x, cy);
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            shift: true,
            ..Default::default()
        },
    });
    settle(rt);
    let selection = rt.selected_text().expect("Shift+Right selects text");
    assert!(!selection.is_empty());
    (idx, selection)
}

fn deliver(rt: &mut Runtime<State>, snapshot: Snapshot) {
    let tx = Arc::new(Mutex::new(None));
    rt.state.updates = Some(Arc::downgrade(&tx));
    publish(&tx, snapshot);
    rt.update(|s, tx| {
        poll(s, 0., tx);
    });
    settle(rt);
}

#[test]
fn follows_tail_but_preserves_keyboard_selection_and_position_above_it() {
    let mut rt = reader();
    let y = |rt: &Runtime<State>| rt.scroll_offset_f64("timeline").unwrap().1;
    let start = y(&rt);
    append(&mut rt, "next");
    assert!(y(&rt) > start, "tail {start} → {}", y(&rt));
    rt.wheel(200., 220., 400.);
    settle(&mut rt);
    assert!(y(&rt) < start);
    let (_, selection) = select_visible_body(&mut rt, None);
    let before = y(&rt);
    append(&mut rt, "later");
    assert_eq!(y(&rt), before);
    assert_eq!(rt.selected_text(), Some(selection));

    let (lx, ly) = rt.find("latest").unwrap();
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    settle(&mut rt);
    assert!(y(&rt) > before);

    rt.wheel(200., 220., 400.);
    settle(&mut rt);
    let _ = select_visible_body(&mut rt, None);
    let a11y_before = format!("{:?}", rt.accessibility_tree());
    assert!(
        a11y_before.contains("blue notebook") && a11y_before.contains("Confidential plan title")
    );

    deliver(&mut rt, Err(UNAVAILABLE));
    assert_eq!(rt.state.page, Err(UNAVAILABLE));
    assert!(rt.find("history").is_none());
    assert_eq!(rt.selected_text(), None);
    let a11y_after = format!("{:?}", rt.accessibility_tree());
    assert!(
        !a11y_after.contains("blue notebook")
            && !a11y_after.contains("Confidential plan title")
            && !a11y_after.contains("Mira")
    );

    // Restoring access after revocation does not resurrect the old selection.
    deliver(&mut rt, decode(&captured_thread(), CAPTURED_ID));
    assert!(rt.find("history").is_some());
    assert_eq!(rt.selected_text(), None);
}

#[test]
fn clears_protected_content_and_selection_on_errors_redaction_and_deletion() {
    for err in [INVALID, "Local server unavailable"] {
        let mut rt = reader();
        let _ = select_visible_body(&mut rt, None);
        deliver(&mut rt, Err(err));
        assert_eq!(rt.state.page, Err(err));
        assert!(rt.find("history").is_none());
        assert_eq!(rt.selected_text(), None);
        let a11y = format!("{:?}", rt.accessibility_tree());
        assert!(!a11y.contains("blue notebook") && !a11y.contains("Confidential plan title"));
    }

    // Worker disconnect and queued revocation ahead of recovery both clear protected state.
    let mut rt = reader();
    let _ = select_visible_body(&mut rt, None);
    let tx = Arc::new(Mutex::new(None));
    rt.state.updates = Some(Arc::downgrade(&tx));
    drop(tx);
    rt.update(|s, tx| {
        poll(s, 0., tx);
    });
    settle(&mut rt);
    assert_eq!(rt.state.page, Err(UNAVAILABLE));
    assert!(rt.find("history").is_none() && rt.selected_text().is_none());

    let mut rt = reader();
    let _ = select_visible_body(&mut rt, None);
    let tx = Arc::new(Mutex::new(None));
    rt.state.updates = Some(Arc::downgrade(&tx));
    for _ in 0..5 {
        publish(&tx, rt.state.page.clone());
    }
    publish(&tx, Err(UNAVAILABLE));
    publish(&tx, decode(&captured_thread(), CAPTURED_ID));
    rt.update(|s, tx| {
        poll(s, 0., tx);
    });
    settle(&mut rt);
    assert_eq!(rt.state.page, Err(UNAVAILABLE));
    assert!(rt.find("history").is_none() && rt.selected_text().is_none());

    // In-place redaction and deletion of a selected message clear selection and old a11y text.
    let mut rt = reader();
    rt.wheel(200., 220., 400.);
    settle(&mut rt);
    let (idx, _) = select_visible_body(&mut rt, None);
    let sentinel = format!("Message {idx} · the blue notebook");
    assert!(format!("{:?}", rt.accessibility_tree()).contains(&sentinel));
    let mut redacted = rt.state.page.clone().unwrap();
    redacted.rows[idx].body = "This message was removed.".into();
    deliver(&mut rt, Ok(redacted));
    assert_eq!(rt.selected_text(), None);
    assert!(!format!("{:?}", rt.accessibility_tree()).contains(&sentinel));

    let (del_idx, _) = select_visible_body(&mut rt, Some(idx));
    let del_sentinel = format!("Message {del_idx} · the blue notebook");
    let mut deleted = rt.state.page.clone().unwrap();
    deleted.rows.remove(del_idx);
    deliver(&mut rt, Ok(deleted));
    assert_eq!(rt.selected_text(), None);
    assert!(rt.find(&format!("body-{del_idx}")).is_none());
    assert!(!format!("{:?}", rt.accessibility_tree()).contains(&del_sentinel));
}

#[test]
fn rejects_ambiguous_rows_and_uses_the_server_title() {
    let sample = captured_thread();
    for (from, to) in [
        (r#""type":"plain""#, r#""type":null"#),
        (r#""format":"markdown""#, r#""format":"other""#),
        (
            "81915ce8-5d6d-49e8-ad1c-059759dfe581",
            "d5a838bd-5153-4e74-adfe-01f63dd4a7c6",
        ),
    ] {
        assert!(sample.contains(from));
        assert_eq!(decode(&sample.replace(from, to), CAPTURED_ID), Err(INVALID));
    }
    let blank = fixture().replace(r#""title":null"#, r#""title":" ""#);
    assert_eq!(decode(&blank, "t").unwrap().title, "Plan");
}
