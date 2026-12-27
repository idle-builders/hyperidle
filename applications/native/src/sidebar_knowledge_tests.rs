//! Knowledge's list: Inbox, the Library fold and the tree of every team's documents.

use super::*;

const PEOPLE: &str = r#"[{"id":"u","name":"Finn Olsen","teams":[{"id":"t1","name":"Product"},{"id":"t2","name":"Growth"}]},{"id":"m","name":"Maya Lin"}]"#;

fn me(read: &str) -> String {
    format!(
        r#"{{"user":{{"id":"u","name":"Finn Olsen"}},"inbox":[{{"id":"n1","readAt":{read},"change":{{"object":"document","objectId":"guide","kind":"changed","actor":"m","at":"2030-01-07T09:00:00Z"}}}}]}}"#
    )
}

fn doc(id: &str, title: &str, team: &str, more: &str) -> String {
    let position = if more.contains("position") {
        ""
    } else {
        r#","position":0"#
    };
    format!(
        r#"{{"id":"{id}","title":"{title}","updatedBy":"u","updatedAt":"2030-01-07T06:00:00Z","scopeId":"{team}"{position}{more}}}"#
    )
}

/// A guide with an app and a draft app inside it, and Maya's draft; Growth has nothing.
fn documents() -> Vec<String> {
    let inside = r#","parentKind":"document","parentId":"guide""#;
    vec![
        doc("guide", "Guide", "t1", ""),
        doc(
            "app",
            "Plans",
            "t1",
            &format!(r#"{inside},"format":"html","position":1"#),
        ),
        doc(
            "both",
            "Sums",
            "t1",
            &format!(r#"{inside},"format":"html","status":"proposed","position":2"#),
        ),
        doc(
            "draft",
            "Rule",
            "t1",
            r#","status":"proposed","position":3"#,
        )
        .replace(r#""updatedBy":"u""#, r#""updatedBy":"m""#),
    ]
}

fn list(rows: &[String]) -> String {
    format!("[{}]", rows.join(","))
}

/// The app on your conversations with every send recorded, `people` and `docs` as answered.
fn shelf(people: &str, docs: &str, inbox: &str) -> (Live, Arc<Mutex<Vec<String>>>) {
    let mut live = Live::new();
    let sent = record(&mut live);
    live.answer("open_user", inbox);
    live.answer("search_users", people);
    live.answer("search_threads", "[]");
    live.answer("search_tasks", "[]");
    live.answer("search_documents", docs);
    live.answer("edit_user", "{}");
    live.answer("edit_document", r#"{"document":{"id":"new"}}"#);
    live.rt.update(|s, _| {
        s.adopt_history();
        s.moment = parse_iso_ms(MOMENT);
        s.sync_sidebar();
    });
    wait(&mut live, |s| {
        let data = &s.sidebar.as_ref().unwrap().data;
        !data.loading()
            && data.docs().is_some()
            && data.threads().is_some()
            && data.tasks().is_some()
            && !data.you().is_empty()
            && !data.names().is_empty()
    });
    live.poll();
    sent.lock().unwrap().clear();
    (live, sent)
}

fn knowledge() -> (Live, Arc<Mutex<Vec<String>>>) {
    shelf(PEOPLE, &list(&documents()), &me("null"))
}

fn go(live: &mut Live, href: &str) {
    let href = href.to_owned();
    live.rt.update(|s, tx| s.follow(&href, tx));
    live.poll();
    live.poll();
}

/// Presses, then lets the app take it in.
fn press(live: &mut Live, key: &str) {
    live.click(key);
    live.poll();
}

fn keys(live: &Live) -> Vec<String> {
    let mut found: Vec<_> = live
        .rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| Some((e.rect[1], e.key?)))
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, key)| key).collect()
}

fn has(live: &Live, key: &str) -> bool {
    keys(live).iter().any(|k| k == key)
}

/// The tree's rows top to bottom, by document or team.
fn tree(live: &Live) -> Vec<String> {
    keys(live)
        .into_iter()
        .filter_map(|key| key.strip_prefix("tree-").map(str::to_owned))
        .filter(|id| {
            id != "top"
                && !["-fold", "-icon", "-title", "-add"]
                    .iter()
                    .any(|part| id.ends_with(part))
        })
        .collect()
}

/// What a row of the tree reads, button by button left to right.
fn words(live: &Live, id: &str) -> Vec<String> {
    let elements = live.rt.elements();
    let row = elements
        .iter()
        .find(|e| !e.exiting && e.key.as_deref() == Some(&format!("tree-{id}")))
        .unwrap_or_else(|| panic!("no row {id}"));
    let [_, y, _, h] = row.rect;
    let mut found: Vec<_> = elements
        .iter()
        .filter(|e| !e.exiting && e.rect[1] >= y && e.rect[1] + e.rect[3] <= y + h)
        .filter_map(|e| Some((e.rect[0], e.text.clone()?)))
        .filter(|(_, text)| text != "›" && text != "+")
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found.into_iter().map(|(_, text)| text).collect()
}

fn folded(live: &Live) -> bool {
    !has(live, "tree-t1")
}

fn knowledge_rows(s: &State) -> Vec<String> {
    s.sidebar
        .as_ref()
        .and_then(|sb| sb.list(Spine::Knowledge))
        .map(|list| list.items.iter().map(|i| i.id.clone()).collect())
        .unwrap_or_default()
}

#[test]
fn inbox_lists_others_drafts_and_unread_edits_over_the_library() {
    let (mut live, sent) = knowledge();
    press(&mut live, "spine-knowledge");
    assert_eq!(address(&live), "/knowledge/draft", "the first row opens");
    assert_eq!(rows(&live), ["row-draft", "row-guide"]);
    assert!(label(&live, "row-draft").contains("Publish?"));
    for words in ["draft by Maya", "Edited by Maya", "Product", "Library"] {
        assert!(live.shows(words), "{words}: {:?}", live.shown());
    }
    assert_eq!(label(&live, "library-fold"), "Library 4");
    assert!(folded(&live), "the open draft is in Inbox");

    // Only an unread edit can be marked seen, which keeps the address.
    assert!(has(&live, "act-guide") && !has(&live, "act-draft"));
    assert_eq!(label(&live, "act-guide"), "Mark seen");
    live.answer("open_user", &me(r#""2030-01-07T10:00:00Z""#));
    press_act(&mut live, "guide");
    until(&mut live, &sent, |sent| at(sent, "open_user").is_some());
    assert_eq!(
        sent_writes(&sent),
        [call("edit_user", r#"{"id":"u","inbox":{"read":["n1"]}}"#)]
    );
    wait(&mut live, |s| {
        !knowledge_rows(s).iter().any(|id| id == "guide")
    });
    live.poll();
    assert_eq!(rows(&live), ["row-draft"]);
    assert_eq!(address(&live), "/knowledge/draft");
}

#[test]
fn the_library_opens_for_a_filed_document_and_stays_as_you_left_it() {
    let (mut live, _) = knowledge();
    press(&mut live, "spine-knowledge");
    assert!(folded(&live));
    press(&mut live, "library-fold");
    assert!(!folded(&live));
    press(&mut live, "library-fold");
    assert!(folded(&live));
    // The tree view has no fold, and what you pressed is kept across it.
    press(&mut live, "view-knowledge-other");
    assert!(!has(&live, "library-fold") && !folded(&live));
    press(&mut live, "view-knowledge-inbox");
    assert!(folded(&live));
    // A document Inbox does not list opens it again.
    go(&mut live, "/knowledge/app");
    assert!(!folded(&live));
    assert_eq!(tree(&live), ["t2", "t1", "guide", "app", "both", "draft"]);
    // Folding it holds while you stay; leaving the section forgets it.
    press(&mut live, "library-fold");
    assert!(folded(&live));
    press(&mut live, "spine-work");
    press(&mut live, "spine-knowledge");
    assert!(!folded(&live));
}

#[test]
fn an_empty_inbox_leaves_the_library_open() {
    let (mut live, _) = shelf(
        PEOPLE,
        &list(&[doc("guide", "Guide", "t1", "")]),
        &me("\"x\""),
    );
    press(&mut live, "spine-knowledge");
    assert_eq!(address(&live), "/knowledge/guide", "the tree's first opens");
    assert!(rows(&live).is_empty() && !folded(&live));
}

#[test]
fn the_tree_has_a_space_per_team_and_says_what_each_row_is() {
    let (mut live, _) = knowledge();
    press(&mut live, "spine-knowledge");
    press(&mut live, "view-knowledge-other");
    // Spaces with documents start unfolded; the empty one is folded and counts nothing.
    assert_eq!(tree(&live), ["t2", "t1", "guide", "draft"]);
    assert_eq!(words(&live, "t2"), ["Growth", "space", "0"]);
    assert_eq!(words(&live, "t1"), ["Product", "space"]);
    assert_eq!(words(&live, "guide"), ["Guide", "2"]);
    assert_eq!(words(&live, "draft"), ["Rule", "draft"]);
    assert_eq!(label(&live, "tree-t2-add"), "New document in Growth");
    assert!(!has(&live, "tree-t2-icon") && has(&live, "tree-guide-icon"));
    assert_eq!(label(&live, "tree-guide-fold"), "Unfold");
    press(&mut live, "tree-guide-fold");
    assert_eq!(tree(&live), ["t2", "t1", "guide", "app", "both", "draft"]);
    assert_eq!(words(&live, "guide"), ["Guide"]);
    assert_eq!(words(&live, "app"), ["Plans", "app"]);
    assert_eq!(words(&live, "both"), ["Sums", "app · draft"]);
    // A space's title folds it, and says how many it holds.
    press(&mut live, "tree-t1-title");
    assert_eq!(tree(&live), ["t2", "t1"]);
    assert_eq!(words(&live, "t1"), ["Product", "space", "2"]);
}

#[test]
fn the_way_to_the_open_document_and_every_space_unfold_when_the_address_changes() {
    let (mut live, _) = knowledge();
    press(&mut live, "spine-knowledge");
    press(&mut live, "view-knowledge-other");
    press(&mut live, "tree-t1-fold");
    go(&mut live, "/knowledge/both");
    assert_eq!(tree(&live), ["t2", "t1", "guide", "app", "both", "draft"]);
    assert_eq!(
        current(&live),
        ["spine-knowledge", "tree-both"],
        "the open document is marked"
    );
    // Any other address does the same.
    press(&mut live, "tree-t1-fold");
    go(&mut live, "/conversations");
    press(&mut live, "spine-knowledge");
    assert!(has(&live, "tree-guide"));
    // And so does a new read of the documents.
    press(&mut live, "tree-t1-fold");
    live.rt.update(|s, _| s.changed("documents"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.docs_reads() > 1
    });
    assert!(has(&live, "tree-guide"));
}

#[test]
fn a_failed_read_leaves_what_you_folded() {
    let (mut live, sent) = knowledge();
    press(&mut live, "spine-knowledge");
    press(&mut live, "view-knowledge-other");
    press(&mut live, "tree-t1-fold");
    live.fail("search_documents");
    live.rt.update(|s, _| s.changed("documents"));
    until(&mut live, &sent, |sent| {
        at(sent, "search_documents").is_some()
    });
    assert!(!has(&live, "tree-guide"));
}

#[test]
fn plus_makes_an_untitled_document_in_the_row_and_opens_it() {
    let new = |scope: &str, parent: &str| {
        call(
            "edit_document",
            &format!(
                r#"{{"title":"Untitled","body":"","scopeKind":"team","scopeId":"{scope}"{parent}}}"#
            ),
        )
    };
    for (row, expected) in [
        ("t2", new("t2", "")),
        (
            "draft",
            new("t1", r#","parent":{"kind":"document","id":"draft"}"#),
        ),
    ] {
        let (mut live, sent) = knowledge();
        press(&mut live, "spine-knowledge");
        press(&mut live, "view-knowledge-other");
        let mut docs = documents();
        let parent = match row {
            "t2" => String::new(),
            row => format!(r#","parentKind":"document","parentId":"{row}""#),
        };
        let team = if row == "t2" { "t2" } else { "t1" };
        docs.push(doc("new", "Untitled", team, &parent));
        live.answer("search_documents", &list(&docs));
        let draft = [
            ("id", "new"),
            ("status", "proposed"),
            ("title", "Untitled"),
            ("body", ""),
        ];
        live.answer("open_document", &crate::knowledge::page_tests::with(&draft));
        press(&mut live, &format!("tree-{row}-add"));
        until(&mut live, &sent, |sent| at(sent, "edit_document").is_some());
        wait(&mut live, |s| {
            let docs = s.sidebar.as_ref().unwrap().data.docs().unwrap();
            docs.iter().any(|d| d.id == "new")
        });
        live.poll();
        assert_eq!(sent_writes(&sent), [expected], "{row}");
        assert_eq!(address(&live), "/knowledge/new", "{row}");
        assert!(has(&live, "tree-new"), "{row}: {:?}", tree(&live));
        // It opens being written, waiting at its empty title.
        crate::work::tests::until(&mut live, |live| {
            live.focused().as_deref() == Some("document-title")
        });
    }
}

#[test]
fn a_refused_new_document_changes_nothing() {
    let (mut live, sent) = knowledge();
    press(&mut live, "spine-knowledge");
    press(&mut live, "view-knowledge-other");
    let was = address(&live);
    live.fail("edit_document");
    press(&mut live, "tree-t2-add");
    until(&mut live, &sent, |sent| at(sent, "edit_document").is_some());
    wait(&mut live, |s| s.sidebar.as_ref().unwrap().adding.is_empty());
    assert_eq!(address(&live), was);
    assert_eq!(words(&live, "t2"), ["Growth", "space", "0"]);
    // The documents were not read again.
    let sent = sent.lock().unwrap();
    assert!(
        !sent
            .iter()
            .any(|s| s.starts_with("search_documents") && s.contains("scopeKind")),
        "{sent:?}"
    );
}

#[test]
fn an_icon_is_picked_under_its_row_and_saved_at_once() {
    let docs = list(&[
        doc("guide", "Guide", "t1", r#","icon":"📌""#),
        doc("note", "Note", "t1", r#","position":1"#),
        doc("other", "Other", "t1", r#","icon":"🤔","position":2"#),
    ]);
    let (mut live, sent) = shelf(PEOPLE, &docs, &me("\"x\""));
    press(&mut live, "spine-knowledge");
    assert_eq!(words(&live, "guide"), ["📌", "Guide"]);
    let choices = |live: &Live| (0..16).filter(|n| has(live, &format!("icon-{n}"))).count();
    let ticked = |live: &Live| -> Vec<String> {
        live.rt
            .accessibility_tree()
            .nodes
            .into_iter()
            .filter_map(|(_, node)| {
                let id = node.author_id()?;
                (node.toggled() == Some(rune::a11y::Toggled::True) && id.starts_with("icon-"))
                    .then(|| id.to_owned())
            })
            .collect()
    };
    press(&mut live, "tree-guide-icon");
    assert_eq!(choices(&live), 16);
    assert_eq!(ticked(&live), ["icon-10"]);
    let y = |live: &Live, key: &str| live.rt.find(key).unwrap().1;
    assert!(y(&live, "tree-guide") < y(&live, "icon-0"));
    assert!(y(&live, "icon-0") < y(&live, "tree-note"), "under its row");
    // Unlisted emoji ticks none; no icon ticks icon-0.
    press(&mut live, "tree-other-icon");
    assert!(ticked(&live).is_empty());
    press(&mut live, "tree-note-icon");
    assert_eq!(ticked(&live), ["icon-0"]);
    // Pressing the icon again closes it; another row's takes its place.
    press(&mut live, "tree-note-icon");
    assert_eq!(choices(&live), 0);
    press(&mut live, "tree-guide-icon");
    press(&mut live, "tree-note-icon");
    assert_eq!(choices(&live), 16);
    assert!(y(&live, "tree-note") < y(&live, "icon-0"));
    // Folding an ancestor hides it and unfolding brings it back; view/section switch, outside click
    // and Escape leave it open.
    press(&mut live, "tree-t1-fold");
    assert_eq!(choices(&live), 0);
    press(&mut live, "tree-t1-fold");
    assert_eq!(choices(&live), 16);
    press(&mut live, "view-knowledge-other");
    assert_eq!(choices(&live), 16);
    press(&mut live, "view-knowledge-inbox");
    assert_eq!(choices(&live), 16);
    press(&mut live, "tree-other-title");
    assert_eq!(choices(&live), 16);
    live.rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    live.rt.frame(1.);
    live.poll();
    assert_eq!(choices(&live), 16);
    press(&mut live, "spine-work");
    press(&mut live, "spine-knowledge");
    assert_eq!(choices(&live), 16);

    // Picking closes the dialog, sends edit_document, and the row's icon changes only after the read.
    let updated = list(&[
        doc("guide", "Guide", "t1", r#","icon":"📌""#),
        doc("note", "Note", "t1", r#","icon":"📣","position":1"#),
        doc("other", "Other", "t1", r#","icon":"🤔","position":2"#),
    ]);
    live.answer("search_documents", &updated);
    press(&mut live, "icon-12");
    assert_eq!(choices(&live), 0);
    assert_eq!(words(&live, "note"), ["Note"], "unchanged before read");
    until(&mut live, &sent, |sent| {
        at(sent, "search_documents").is_some()
    });
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.docs_reads() > 1
    });
    live.poll();
    assert_eq!(words(&live, "note"), ["📣", "Note"]);
    press(&mut live, "tree-guide-icon");
    press(&mut live, "icon-0");
    until(&mut live, &sent, |sent| {
        sent.iter()
            .filter(|s| s.starts_with("edit_document"))
            .count()
            == 2
    });
    assert_eq!(
        sent_writes(&sent),
        [
            call("edit_document", r#"{"id":"note","icon":"📣"}"#),
            call("edit_document", r#"{"id":"guide","icon":null}"#),
        ]
    );
}

#[test]
fn without_teams_the_tree_says_there_are_no_documents() {
    let people = r#"[{"id":"u","name":"Finn Olsen"}]"#;
    let (mut live, _) = shelf(people, "[]", &me("\"x\""));
    press(&mut live, "spine-knowledge");
    assert_eq!(address(&live), "/knowledge");
    assert_eq!(label(&live, "library-fold"), "Library 0");
    assert!(live.shows("No documents yet."));
    press(&mut live, "view-knowledge-other");
    assert!(live.shows("No documents yet."));
}

#[test]
fn bare_knowledge_shows_the_spaces_beside_a_blank_page() {
    let (mut live, _) = shelf(PEOPLE, "[]", &me("\"x\""));
    press(&mut live, "spine-knowledge");
    assert_eq!(address(&live), "/knowledge");
    assert_eq!(tree(&live), ["t2", "t1"]);
    assert!(!has(&live, "knowledge-back") && !live.shows("No documents yet."));
}

#[test]
fn a_long_tree_builds_only_the_rows_near_view() {
    let docs: Vec<_> = (0..3000)
        .map(|n| doc(&format!("d{n}"), &format!("Page {n}"), "t1", ""))
        .collect();
    let (mut live, _) = shelf(PEOPLE, &list(&docs), &me("\"x\""));
    press(&mut live, "spine-knowledge");
    let built = tree(&live).len();
    assert!((10..200).contains(&built), "{built}");
}

#[test]
fn the_keyboard_folds_and_picks_in_the_tree() {
    let (mut live, sent) = knowledge();
    press(&mut live, "spine-knowledge");
    press(&mut live, "view-knowledge-other");
    let key = |live: &mut Live, target: &'static str, k: Key| {
        live.focus(target);
        let ev = KeyEvent {
            key: k,
            mods: Mods::default(),
        };
        live.rt.key(ev.clone());
        live.rt.key_up(ev);
        live.rt.frame(1.);
        live.poll();
    };
    key(&mut live, "tree-guide-fold", Key::Enter);
    assert!(has(&live, "tree-app"));
    key(&mut live, "tree-app-icon", Key::Enter);
    assert!(has(&live, "icon-15"));
    // Folding the row itself keeps its own icon picker open underneath.
    key(&mut live, "tree-guide-icon", Key::Enter);
    key(&mut live, "tree-guide-fold", Key::Enter);
    assert!(!has(&live, "tree-app") && has(&live, "icon-15"));
    // Keyboard Enter and Space pick and clear an icon.
    key(&mut live, "icon-12", Key::Enter);
    assert!(!has(&live, "icon-12"));
    key(&mut live, "tree-guide-icon", Key::Text(" ".into()));
    key(&mut live, "icon-0", Key::Text(" ".into()));
    until(&mut live, &sent, |sent| {
        sent.iter()
            .filter(|s| s.starts_with("edit_document"))
            .count()
            == 2
    });
    assert_eq!(
        sent_writes(&sent),
        [
            call("edit_document", r#"{"id":"guide","icon":"📣"}"#),
            call("edit_document", r#"{"id":"guide","icon":null}"#),
        ]
    );
    key(&mut live, "tree-guide-fold", Key::Enter);
    key(&mut live, "tree-app-title", Key::Enter);
    assert_eq!(address(&live), "/knowledge/app");
}

#[test]
fn library_fold_follows_every_rule_of_inbox_bare_address_section_and_writing() {
    let (mut live, _) = knowledge();
    // Bare /knowledge with non-empty inbox starts open; pressing shut holds across an inbox doc
    // and back to bare /knowledge ("" is falsy in the old effect).
    go(&mut live, "/knowledge");
    assert!(!folded(&live));
    press(&mut live, "library-fold");
    assert!(folded(&live));
    go(&mut live, "/knowledge/draft");
    assert!(folded(&live));
    go(&mut live, "/knowledge");
    assert!(folded(&live), "bare /knowledge keeps manual close");

    // Pressed open on an inbox doc stays open on another inbox doc, resets on leaving Knowledge.
    go(&mut live, "/knowledge/draft");
    press(&mut live, "library-fold");
    assert!(!folded(&live));
    go(&mut live, "/knowledge/guide");
    assert!(!folded(&live));
    press(&mut live, "spine-work");
    press(&mut live, "spine-knowledge");
    assert!(folded(&live), "leaving section resets manual open");

    // On a filed doc: pressed shut holds on /people/me (same Knowledge spine), re-opens for another
    // filed doc or returning from /people/me.
    go(&mut live, "/knowledge/app");
    assert!(!folded(&live));
    press(&mut live, "library-fold");
    assert!(folded(&live));
    go(&mut live, "/people/me");
    assert!(folded(&live));
    go(&mut live, "/knowledge/app");
    assert!(!folded(&live));
    press(&mut live, "library-fold");
    go(&mut live, "/knowledge/both");
    assert!(!folded(&live), "another filed doc re-opens library");

    // While writing in a filed doc: switching spine updates Library without leaving the document.
    live.write_in("both");
    live.focus("document-text");
    live.rt.key(KeyEvent {
        key: Key::Text("a".into()),
        mods: Mods::default(),
    });
    live.poll();
    assert!(live.rt.state.writing());
    press(&mut live, "library-fold");
    assert!(folded(&live));
    // Two immediate spine switches without an intervening poll still reset Library.
    live.click("spine-work");
    assert_eq!(address(&live), "/knowledge/both");
    live.click("spine-knowledge");
    live.poll();
    assert_eq!(address(&live), "/knowledge/both");
    assert!(!folded(&live), "spine switch while writing resets library");

    // With inbox empty on a filed doc: press shut, then a new unrelated inbox item re-opens it.
    live.click("document-done");
    live.poll();
    live.answer(
        "search_documents",
        &list(&[
            doc("guide", "Guide", "t1", ""),
            doc("other", "Other", "t1", ""),
        ]),
    );
    live.answer("open_user", &me("\"read\""));
    live.rt.update(|s, _| {
        s.changed("documents");
        s.changed("user:u");
    });
    wait(&mut live, |s| knowledge_rows(s).is_empty());
    go(&mut live, "/knowledge/guide");
    assert!(!folded(&live));
    press(&mut live, "library-fold");
    assert!(folded(&live));
    let mut next = vec![
        doc("guide", "Guide", "t1", ""),
        doc("other", "Other", "t1", ""),
    ];
    next.push(
        doc("draft", "Rule", "t1", r#","status":"proposed""#)
            .replace(r#""updatedBy":"u""#, r#""updatedBy":"m""#),
    );
    live.answer("search_documents", &list(&next));
    live.rt.update(|s, _| s.changed("documents"));
    wait(&mut live, |s| {
        knowledge_rows(s).iter().any(|id| id == "draft")
    });
    live.poll();
    assert!(
        !folded(&live),
        "inbox turning non-empty re-opens for filed doc"
    );
}

#[test]
fn parent_folded_by_hand_unfolds_for_sibling_and_empty_space_stays_as_toggled() {
    let (mut live, _) = knowledge();
    press(&mut live, "spine-knowledge");
    press(&mut live, "view-knowledge-other");

    // Empty team starts folded; unfolding/folding it by hand survives a new read until it gets a doc.
    assert_eq!(words(&live, "t2"), ["Growth", "space", "0"]);
    press(&mut live, "tree-t2-fold");
    assert_eq!(words(&live, "t2"), ["Growth", "space"]);
    let before = live.rt.state.sidebar.as_ref().unwrap().data.docs_reads();
    live.rt.update(|s, _| s.changed("documents"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.docs_reads() > before
    });
    assert_eq!(words(&live, "t2"), ["Growth", "space"]);
    press(&mut live, "tree-t2-fold");
    assert_eq!(words(&live, "t2"), ["Growth", "space", "0"]);
    let before = live.rt.state.sidebar.as_ref().unwrap().data.docs_reads();
    live.rt.update(|s, _| s.changed("documents"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.docs_reads() > before
    });
    assert_eq!(words(&live, "t2"), ["Growth", "space", "0"]);

    // Parent folded by hand unfolds again when opening a sibling document under it.
    go(&mut live, "/knowledge/app");
    assert!(has(&live, "tree-app"));
    press(&mut live, "tree-guide-fold");
    assert!(!has(&live, "tree-app"));
    go(&mut live, "/knowledge/both");
    assert!(has(&live, "tree-both") && has(&live, "tree-app"));
}

#[test]
fn mark_seen_sends_only_unread_notifications_for_that_document() {
    let inbox = r#"{"user":{"id":"u","name":"Finn Olsen"},"inbox":[
        {"id":"n-doc-1","readAt":null,"change":{"object":"document","objectId":"guide","kind":"changed","actor":"m","at":"2030-01-07T09:00:00Z"}},
        {"id":"n-doc-2","readAt":null,"change":{"object":"document","objectId":"guide","kind":"changed","actor":"m","at":"2030-01-07T09:30:00Z"}},
        {"id":"n-doc-read","readAt":"2030-01-07T08:00:00Z","change":{"object":"document","objectId":"guide","kind":"changed","actor":"m","at":"2030-01-07T08:00:00Z"}},
        {"id":"n-other","readAt":null,"change":{"object":"thread","objectId":"guide","kind":"message","actor":"m","at":"2030-01-07T09:00:00Z"}}
    ]}"#;
    let (mut live, sent) = shelf(PEOPLE, &list(&documents()), inbox);
    press(&mut live, "spine-knowledge");
    live.answer("open_user", &me("\"done\""));
    press_act(&mut live, "guide");
    until(&mut live, &sent, |sent| at(sent, "open_user").is_some());
    assert_eq!(
        sent_writes(&sent),
        [call(
            "edit_user",
            r#"{"id":"u","inbox":{"read":["n-doc-1","n-doc-2"]}}"#
        )]
    );
}

#[test]
fn plus_handles_two_quick_presses_leaving_section_writing_and_sign_out() {
    let (mut live, sent) = knowledge();
    press(&mut live, "spine-knowledge");
    press(&mut live, "view-knowledge-other");

    // Two quick presses both send edit_document and land on the created document.
    live.click("tree-t2-add");
    live.click("tree-t2-add");
    until(&mut live, &sent, |sent| {
        sent.iter()
            .filter(|s| s.starts_with("edit_document"))
            .count()
            == 2
    });
    wait(&mut live, |s| s.sidebar.as_ref().unwrap().adding.is_empty());
    assert_eq!(address(&live), "/knowledge/new");

    // Leaving Knowledge while + is in flight still unfolds and opens the new document.
    live.answer("edit_document", r#"{"document":{"id":"away"}}"#);
    live.click("tree-t1-add");
    press(&mut live, "spine-work");
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().adding.is_empty()
            && s.navigation.places.history.current().to_string() == "/knowledge/away"
    });
    assert_eq!(address(&live), "/knowledge/away");

    // While writing in a document, + saves what was written and opens the new document.
    live.write_in("away");
    live.focus("document-text");
    live.rt.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Mods::default(),
    });
    live.poll();
    assert!(live.rt.state.writing());
    live.answer("edit_document", r#"{"document":{"id":"while-writing"}}"#);
    press(&mut live, "tree-t2-add");
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().adding.is_empty()
            && s.navigation.places.history.current().to_string() == "/knowledge/while-writing"
    });
    assert!(!live.rt.state.writing());

    // Signing out while + is in flight drops the sidebar and ignores the late reply.
    live.answer("edit_document", r#"{"document":{"id":"after-signout"}}"#);
    live.click("tree-t2-add");
    live.rt.update(|s, _| {
        s.sidebar = None;
        s.status = Err("signed out");
    });
    live.poll();
    assert_ne!(address(&live), "/knowledge/after-signout");
}

#[test]
fn opening_knowledge_reopens_remembered_deleted_document() {
    let (mut live, _) = knowledge();
    press(&mut live, "spine-knowledge");
    go(&mut live, "/knowledge/guide");
    press(&mut live, "spine-work");
    // Document is deleted on the server; returning to Knowledge still reopens the remembered URL.
    live.answer("search_documents", "[]");
    live.rt.update(|s, _| s.changed("documents"));
    wait(&mut live, |s| {
        s.sidebar.as_ref().unwrap().data.docs().unwrap().is_empty()
    });
    press(&mut live, "spine-knowledge");
    assert_eq!(address(&live), "/knowledge/guide");
}

/// The page reads every document for the disciplines offered in `For …`, however you reach it.
#[test]
fn a_document_opened_from_the_list_reads_where_it_can_move() {
    let (mut live, sent) = knowledge();
    press(&mut live, "spine-knowledge");
    assert_eq!(address(&live), "/knowledge/draft");
    // The list's own read is of the team spaces alone; the page's is of every document.
    until(&mut live, &sent, |sent| {
        sent.iter().any(|s| {
            s.starts_with("search_documents") && s.contains("inTree") && !s.contains("scopeKind")
        })
    });
}
