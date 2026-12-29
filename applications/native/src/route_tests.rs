//! route_fixture.json is what the old app reads from each address: react-router 8.5.0's
//! matching and URLSearchParams, run under Node; `written` are the forms its code builds.

use super::*;
use serde_json::Value;

fn fixture() -> Value {
    crate::local::json(include_str!("route_fixture.json")).unwrap()
}

/// A route in the fixture's words.
fn said(route: &Route) -> Value {
    let text = |v: &str| Value::from(v);
    let maybe = |v: &Option<String>| v.as_deref().map_or(Value::Null, Value::from);
    let (page, mut fields) = match &route.page {
        Page::Conversations => ("/conversations", vec![]),
        Page::NewConversation { team } => ("/conversations/new", vec![("team", maybe(team))]),
        Page::Conversation { id, review, first } => (
            "/conversations/:id",
            vec![
                ("id", text(id)),
                ("review", maybe(review)),
                ("first", (*first).into()),
            ],
        ),
        Page::Work => ("/work", vec![]),
        Page::Task { id, part } => ("/work/:id", vec![("id", text(id)), ("part", maybe(part))]),
        Page::Knowledge => ("/knowledge", vec![]),
        Page::Document { id, edit } => (
            "/knowledge/:id",
            vec![("id", text(id)), ("edit", (*edit).into())],
        ),
        Page::Person { id, open } => ("/people/:id", vec![("id", text(id)), ("open", maybe(open))]),
        Page::Team { name } => ("/teams/:id", vec![("id", text(name))]),
        Page::Workflow { id } => ("/workflows/:id", vec![("id", text(id))]),
        Page::Plugin { id, team } => (
            "/plugins/:id",
            vec![("id", text(id)), ("team", maybe(team))],
        ),
        Page::Start => ("/start", vec![]),
    };
    fields.push(("page", text(page)));
    if let Some(app) = &route.app {
        let parts = match app {
            AppRef::Document(id) => vec![text("document"), text(id)],
            AppRef::Task(id) => vec![text("task"), text(id)],
            AppRef::Message { thread, id } => vec![text("message"), text(thread), text(id)],
        };
        fields.push(("app", Value::Array(parts)));
    }
    Value::Object(fields.into_iter().map(|(k, v)| (k.into(), v)).collect())
}

fn sorted(value: &Value) -> Vec<(String, String)> {
    let Value::Object(fields) = value else {
        panic!("{value:?}")
    };
    let mut out: Vec<_> = fields
        .iter()
        .map(|(k, v)| (k.to_string(), format!("{v:?}")))
        .collect();
    out.sort();
    out
}

#[test]
fn every_address_reads_as_the_old_app_reads_it() {
    let fixture = fixture();
    let cases = fixture.get("read").and_then(Value::as_array).unwrap();
    assert!(cases.len() >= 50);
    for case in cases {
        let case = case.as_array().unwrap();
        let address = case[0].as_str().unwrap();
        assert_eq!(
            sorted(&said(&Route::parse(address))),
            sorted(&case[1]),
            "{address}"
        );
    }
}

#[test]
fn every_address_is_written_as_the_old_app_writes_it() {
    let fixture = fixture();
    let written = fixture.get("written").and_then(Value::as_array).unwrap();
    for address in written {
        let address = address.as_str().unwrap();
        assert_eq!(Route::parse(address).to_string(), address);
    }
}

#[test]
fn history_pushes_replaces_and_drops_what_was_ahead() {
    let mut history = History::default();
    let at = |h: &History| h.current().to_string();
    assert_eq!(at(&history), "/conversations");
    assert!(!history.back() && !history.forward());
    history.push(Route::task("a"));
    // `navigate` to where you are is a second entry.
    history.push(Route::task("a"));
    assert_eq!(history.previous(), Some(&Route::task("a")));
    history.push(Route::document("d"));
    assert!(history.back() && history.back() && history.back());
    assert_eq!(at(&history), "/conversations");
    assert!(!history.back());
    assert!(history.forward());
    assert_eq!(at(&history), "/work/a");
    // Going somewhere after going back drops what was ahead.
    history.replace(Route::task("b"));
    history.push(Route::person("p"));
    assert!(!history.forward());
    assert!(history.back());
    assert_eq!(at(&history), "/work/b");
}

#[test]
fn back_keeps_the_last_fifty_addresses_like_chromium() {
    let mut history = History::default();
    for i in 1..=80 {
        history.push(Route::task(i.to_string()));
    }
    assert_eq!(history.entries.len(), 50);
    while history.back() {}
    assert_eq!(history.current(), &Route::task("31"));
    assert!(history.forward());
    assert_eq!(history.current(), &Route::task("32"));
}
