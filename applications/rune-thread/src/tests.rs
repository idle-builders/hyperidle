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
    assert_eq!(exchange("503 Unavailable", "", b""), Err(OFFLINE));
    let target = TcpListener::bind("127.0.0.1:0").unwrap();
    target.set_nonblocking(true).unwrap();
    let location = format!(
        "Location: http://{}/other\r\n",
        target.local_addr().unwrap()
    );
    assert_eq!(exchange("302 Found", &location, b""), Err(INVALID));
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
            sender: "u".into(),
            client_key: None,
            id: i.to_string(),
            author: "Mira".into(),
            agent: false,
            body: format!("Message {i} · the blue notebook is beside the window."),
        })
        .collect();
    let mut rt = Runtime::new(
        State::new(Ok(page)),
        view,
        (640., 480.),
        Env::new(false, 2.),
    );
    settle(&mut rt);
    rt
}

fn append(rt: &mut Runtime<State>, id: &str) {
    rt.state.page.as_mut().unwrap().rows.push(Message {
        sender: "u".into(),
        client_key: None,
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
    for err in [INVALID, OFFLINE] {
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

#[test]
fn a_lost_ack_keeps_one_exact_draft_until_confirmed() {
    let mut rt = reader();
    let (tx, rx) = mpsc::channel();
    rt.state.sender = Some(tx);
    let click = |rt: &mut Runtime<State>, id: &str| {
        settle(rt);
        let (x, y) = rt.find(id).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    };
    let draft = "Hello 東京 🌿\nSecond line";
    rt.state.draft = TextEdit::new(draft);
    rt.invalidate();
    click(&mut rt, "send");
    let first = rx.try_recv().unwrap();
    assert_eq!(first.text, draft);
    assert!(rt.find("send").is_none());
    first.reply.send(Receipt::Uncertain).unwrap();
    rt.update(|s, t| {
        poll(s, 0., t);
    });
    click(&mut rt, "retry");
    let retry = rx.try_recv().unwrap();
    assert_eq!((retry.key, retry.text), (first.key, first.text));
    retry.reply.send(Receipt::Sent).unwrap();
    rt.update(|s, t| {
        poll(s, 0., t);
    });
    assert_eq!(rt.state.draft.text, "");
    assert!(matches!(rt.state.delivery, Delivery::Editing));
}

#[test]
fn draft_survives_refresh_but_is_cleared_on_denial() {
    let mut rt = reader();
    rt.state.draft = TextEdit::new("Private note");
    rt.state.draft.set_selection(0, 7);
    append(&mut rt, "new");
    assert_eq!(rt.state.draft.selected(), "Private");
    deliver(&mut rt, Err(UNAVAILABLE));
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.find("draft").is_none());
}

#[test]
fn long_history_opens_at_latest_and_keeps_the_start_stable() {
    let mut rt = reader();
    let page = rt.state.page.as_mut().unwrap();
    let mut row = page.rows[0].clone();
    for i in 35..1000 {
        row.id = i.to_string();
        page.rows.push(row.clone());
    }
    let snapshot = rt.state.page.clone();
    rt.state.page = Err(UNAVAILABLE);
    deliver(&mut rt, snapshot);
    assert!(rt.find("body-0").is_none());
    assert!(rt.find("body-999").is_some());
    let start = rt.state.start;
    let mut next = rt.state.page.clone().unwrap();
    row.id = "1000".into();
    next.rows.push(row);
    deliver(&mut rt, Ok(next));
    assert_eq!(rt.state.start, start);
    let (x, y) = rt.find("earlier").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(rt.state.start, 840);
    assert!(rt.find("body-840").is_some());
    assert!((0.0..480.).contains(&rt.find("body-920").unwrap().1));
    rt.wheel(200., 220., 20000.);
    settle(&mut rt);
    rt.wheel(200., 220., -400.);
    settle(&mut rt);
    let before = rt.find("body-846").unwrap();
    let mut next = rt.state.page.clone().unwrap();
    next.rows.remove(840);
    deliver(&mut rt, Ok(next));
    assert!((rt.find("body-846").unwrap().1 - before.1).abs() < 0.5);
    let (x, y) = rt.find("latest").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(rt.state.start, 920);
    assert!(rt.scroll_offset_f64("timeline").unwrap().1 > 2000.);
}

#[test]
fn compose_through_an_incoming_message_and_correct_a_refused_draft() {
    let mut rt = reader();
    let (tx, rx) = mpsc::channel();
    rt.state.sender = Some(tx);
    let (x, y) = rt.find("draft").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.paste("Hello");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.key_up(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.ime(rune::Ime::Preedit("に".into(), Some((0, 3)), vec![]));
    append(&mut rt, "during");
    assert!(rt.state.draft.is_composing());
    rt.state.submit();
    assert!(rx.try_recv().is_err());
    rt.ime(rune::Ime::Commit("日本".into()));
    settle(&mut rt);
    assert_eq!(rt.state.draft.text, "Hello\n日本");
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            cmd: true,
            ..Default::default()
        },
    });
    settle(&mut rt);
    let sent = rx.try_recv().unwrap();
    sent.reply.send(Receipt::Refused("Check text")).unwrap();
    rt.update(|s, t| {
        poll(s, 0., t);
    });
    assert_eq!(rt.state.draft.text, sent.text);
    rt.state.draft.insert("!");
    rt.state.submit();
    let edited = rx.try_recv().unwrap();
    assert_ne!(edited.key, sent.key);
    edited.reply.send(Receipt::Denied).unwrap();
    rt.update(|s, t| {
        poll(s, 0., t);
    });
    assert!(rt.state.draft.text.is_empty());
    assert_eq!(rt.state.page, Err(UNAVAILABLE));
}

#[test]
fn blank_and_overlong_drafts_cannot_send() {
    let mut s = State::new(decode(&fixture(), "t"));
    for text in [" \n ".to_string(), "🌿".repeat(8193)] {
        s.draft = TextEdit::new(text);
        assert!(!s.valid());
    }
    s.draft = TextEdit::new("🌿".repeat(8192));
    assert!(s.valid());
}
#[test]
fn a_denial_takes_precedence_over_a_transient_outage() {
    let mut rt = reader();
    rt.state.draft = TextEdit::new("unsent");
    let restored = rt.state.page.clone();
    deliver(&mut rt, Err(OFFLINE));
    assert!(rt.find("history").is_none());
    deliver(&mut rt, restored);
    assert_eq!(rt.state.draft.text, "unsent");
    let slot = Arc::new(Mutex::new(None));
    rt.state.updates = Some(Arc::downgrade(&slot));
    assert!(!publish(&slot, Err(OFFLINE)));
    assert!(publish(&slot, Err(UNAVAILABLE)));
    assert!(publish(&slot, rt.state.page.clone()));
    rt.update(|s, tx| {
        poll(s, 0., tx);
    });
    assert!(rt.state.draft.text.is_empty());
}

#[test]
fn long_drafts_scroll_to_caret_and_can_be_discarded_after_uncertain_delivery() {
    let mut rt = reader();
    let (x, y) = rt.find("draft").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.paste("one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\nten");
    settle(&mut rt);
    assert!(rt.scroll_offset_f64("draft-scroll").unwrap().1 > 0.);
    rt.state.delivery = Delivery::Uncertain("test-retry".into());
    rt.invalidate();
    settle(&mut rt);
    let (x, y) = rt.find("discard").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.state.draft.text.is_empty());
    assert!(rt.find("draft").is_some());
}

#[test]
fn a_refreshed_message_only_confirms_its_own_sender_and_exact_draft() {
    let page = decode(&captured_thread(), CAPTURED_ID).unwrap();
    let row = &page.rows[0];
    let key = row.client_key.as_deref().unwrap();
    assert!(page.confirms(&row.sender, key, &row.body));
    assert!(!page.confirms(&page.rows[1].sender, key, &row.body));
    assert!(!page.confirms(&row.sender, "another-key", &row.body));
    assert!(!page.confirms(&row.sender, key, "edited"));
}
