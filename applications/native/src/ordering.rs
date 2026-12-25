use crate::{
    local::Connection,
    reader::{Failure, object, string},
};
use rune_http::Client;
use rune_json::Value;

const PAGE: usize = 20;

#[derive(Debug, PartialEq, Eq)]
pub struct Item {
    pub id: String,
    pub title: String,
    position: i32,
    pinned: bool,
    archived: bool,
    at: String,
    need: Option<&'static str>,
}

pub fn apply_positions(
    client: &Client,
    link: &Connection,
    changes: &[(String, u32)],
) -> Result<(), Failure> {
    if changes.is_empty() || changes.iter().any(|(_, p)| *p > i32::MAX as u32) {
        return Err(Failure::Other);
    }
    for (id, pos) in changes {
        let body = object([
            ("id", id.as_str().into()),
            ("position", u64::from(*pos).into()),
        ]);
        let data = crate::threads::call_action(client, link, "adjust_thread", body, true)?;
        let thread = data.get("thread").ok_or(Failure::Other)?;
        if string(thread, "id") != Some(id.as_str())
            || thread.get("position").and_then(Value::as_u64) != Some(u64::from(*pos))
        {
            return Err(Failure::Other);
        }
    }
    Ok(())
}

pub fn parse(data: Value) -> Result<Vec<Item>, Failure> {
    let mut ids = std::collections::HashSet::new();
    let mut out = Vec::new();
    for r in data.as_array().ok_or(Failure::Other)? {
        let id = string(r, "id")
            .filter(|s| !s.is_empty())
            .ok_or(Failure::Other)?;
        if !ids.insert(id) {
            return Err(Failure::Other);
        }
        let pos = r
            .get("position")
            .and_then(Value::as_i64)
            .and_then(|p| i32::try_from(p).ok());
        let archived = match r.get("resolvedAt") {
            Some(Value::Null) => false,
            Some(Value::String(s)) if !s.is_empty() => true,
            _ => return Err(Failure::Other),
        };
        let need = match r.get("need") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(match s.as_str() {
                "stuck" => "Stuck",
                "input" => "Needs input",
                "review" => "Needs review",
                _ => return Err(Failure::Other),
            }),
            _ => return Err(Failure::Other),
        };
        let title = string(r, "computedTitle").filter(|s| !s.is_empty());
        let at = string(r, "lastActiveAt").filter(|s| !s.is_empty());
        let pinned = r.get("pinned").and_then(Value::as_bool);
        out.push(Item {
            id: id.into(),
            title: title.ok_or(Failure::Other)?.into(),
            position: pos.ok_or(Failure::Other)?,
            pinned: pinned.ok_or(Failure::Other)?,
            archived,
            at: at.ok_or(Failure::Other)?.into(),
            need,
        });
    }
    Ok(out)
}

pub fn ordered(rows: &[Item], mine: bool, archived: bool) -> Vec<&Item> {
    let mut out: Vec<_> = rows
        .iter()
        .filter(|r| mine || (r.archived && r.need.is_none()) == archived)
        .collect();
    out.sort_by(|a, b| {
        let primary = if mine {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| match (a.pinned, b.pinned) {
                    (true, true) => a.position.cmp(&b.position),
                    _ => std::cmp::Ordering::Equal,
                })
        } else {
            b.need.is_some().cmp(&a.need.is_some())
        };
        primary
            .then_with(|| b.at.cmp(&a.at))
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}

pub fn position_changes(pinned: &[&Item], from_id: &str, to_id: &str) -> Vec<(String, u32)> {
    let from = pinned.iter().position(|r| r.id == from_id);
    let to = pinned.iter().position(|r| r.id == to_id);
    let (Some(from), Some(to)) = (from, to) else {
        return Vec::new();
    };
    if from == to {
        return Vec::new();
    }
    let mut moved = pinned.to_vec();
    let item = moved.remove(from);
    moved.insert(to, item);
    let mut prev = -1_i64;
    let mut targets = Vec::with_capacity(moved.len());
    for (i, item) in moved.iter().enumerate() {
        prev = (prev + 1).max(i64::from(pinned[i].position).max(0));
        targets.push((*item, prev));
    }
    let overflow = prev > i64::from(i32::MAX);
    targets
        .into_iter()
        .enumerate()
        .filter_map(|(i, (item, next))| {
            let pos = if overflow { i as u32 } else { next as u32 };
            (i64::from(item.position) != i64::from(pos)).then(|| (item.id.clone(), pos))
        })
        .collect()
}

#[derive(Default)]
pub struct List {
    pub mine: bool,
    pub archived: bool,
    pub page: usize,
}

pub fn view(state: &crate::State, rows: &[Item]) -> rune::El {
    use crate::{
        State,
        reader::{Query, Window, button},
    };
    use rune::{Color, El, col, el, row, text};
    let tab = |k: &str, l: &str, on: bool| -> El {
        let fill = Color::srgb(if on { 0x17604f } else { 0xe9e5dc });
        let fg = Color::srgb(if on { 0xffffff } else { 0x282622 });
        let a11y = if on {
            format!("{l}, selected")
        } else {
            l.into()
        };
        el().key(k)
            .role("button")
            .label(a11y)
            .focusable(true)
            .px(10.)
            .py(7.)
            .radius(6.)
            .fill(fill)
            .child(text(l).color(fg).wrap())
    };
    let list = &state.reader.ordering;
    let items = ordered(rows, list.mine, list.archived);
    let n_pin = if list.mine {
        items.iter().take_while(|r| r.pinned).count()
    } else {
        0
    };
    let pinned = &items[..n_pin];
    let pages = items.len().div_ceil(PAGE).max(1);
    let requested_page = list.page;
    let page = list.page.min(pages - 1);
    let b_in = tab("order-inbox", "Inbox", !list.mine && !list.archived)
        .on_press(|s: &mut State| s.reader.ordering = List::default());
    let b_my = tab("order-mine", "My order", list.mine).on_press(|s: &mut State| {
        s.reader.ordering = List {
            mine: true,
            ..List::default()
        }
    });
    let b_ar =
        tab("order-archived", "Archived", !list.mine && list.archived).on_press(|s: &mut State| {
            s.reader.ordering = List {
                archived: true,
                ..List::default()
            }
        });
    let mut out = col()
        .gap(7.)
        .w_full()
        .child(row().gap(8.).child(b_in).child(b_my).child(b_ar));
    for (index, item) in items.iter().enumerate().skip(page * PAGE).take(PAGE) {
        let id = item.id.clone();
        let open = button(format!("thread-{id}"), &item.title).on_press(move |s: &mut State| {
            s.find.clear_return();
            s.navigate(Query::Window(id.clone(), Window::Latest));
        });
        let mut line = row().key(format!("row-{}", item.id)).gap(8.).child(open);
        if let Some(label) = item.need {
            line = line.child(text(label).wrap());
        } else if !list.mine
            && let Ok(session) = &state.status
            && !session.user.is_empty()
        {
            let session = session.clone();
            let archived = item.archived;
            let id = item.id.clone();
            line = line.child(
                button(
                    format!("archive-{id}"),
                    if archived { "Reopen" } else { "Archive" },
                )
                .on_press(move |s: &mut State| {
                    let list = &s.reader.ordering;
                    if s.status.as_ref() == Ok(&session)
                        && s.navigation.is_home()
                        && !s.you.open
                        && !s.conversation.open
                        && !s.find.active
                        && !s.tasks.is_open()
                        && !s.reader.controls.open
                        && s.reader.thread_id().is_none()
                        && !list.mine
                        && list.archived == archived
                        && ordered(&s.reader.recent, false, archived)
                            .get(index)
                            .is_some_and(|row| row.id == id && row.need.is_none())
                        && list.page == requested_page
                    {
                        s.read_archive(id.clone(), !archived);
                    }
                }),
            );
        }
        if list.mine && item.pinned {
            let moves = [
                ("move-up", "Move up", index.checked_sub(1)),
                (
                    "move-down",
                    "Move down",
                    (index + 1 < n_pin).then_some(index + 1),
                ),
            ];
            for (k, lbl, t) in moves {
                if let Some(t) = t {
                    let ch = position_changes(pinned, &item.id, &pinned[t].id);
                    if !ch.is_empty() {
                        let b = button(format!("{k}-{}", item.id), lbl)
                            .on_press(move |s: &mut State| s.read_order_position(ch.clone()));
                        line = line.child(b);
                    }
                }
            }
        }
        out = out.child(line);
    }
    if items.is_empty() && !(rows.is_empty() && state.reader.has_notice()) {
        let lbl = if rows.is_empty() && state.reader.loading() {
            "Loading conversations…"
        } else {
            "No conversations"
        };
        out = out.child(text(lbl).color(Color::srgb(0x655e53)));
    }
    let prev = button("order-prev", "Previous page")
        .on_press(move |s: &mut State| s.reader.ordering.page = page.saturating_sub(1));
    let next = button("order-next", "Next page")
        .on_press(move |s: &mut State| s.reader.ordering.page = (page + 1).min(pages - 1));
    out.child(
        row()
            .gap(8.)
            .child(prev)
            .child(text(format!("Page {} of {}", page + 1, pages)))
            .child(next),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        State,
        local::json,
        reader::{Output, Query},
    };
    use rune_http::{ClientConfig, ProxyConfig};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::mpsc,
        thread,
    };

    fn state() -> State {
        State {
            look: Default::default(),
            lost: false,
            navigation: Default::default(),
            profile: Default::default(),
            status: Err(""),
            notice: None,
            pending: false,
            name: Default::default(),
            company: Default::default(),
            commands: None,
            reader: Default::default(),
            find: Default::default(),
            conversation: Default::default(),
            tasks: Default::default(),
            you: Default::default(),
            composer: Default::default(),
            messages: Default::default(),
            delivery: None,
            updates: None,
        }
    }

    #[test]
    fn order_wire_and_ui_use_integer_contract_and_preserve_error_state() {
        let rows = parse(json(r#"[{"id":"a","computedTitle":"A","position":0,"pinned":true,"resolvedAt":null,"lastActiveAt":"2","need":null},{"id":"b","computedTitle":"B","position":0,"pinned":true,"resolvedAt":null,"lastActiveAt":"1","need":null},{"id":"c","computedTitle":"C","position":0,"pinned":false,"resolvedAt":"now","lastActiveAt":"3","need":null}]"#).unwrap()).unwrap();
        let mine = ordered(&rows, true, false);
        assert_eq!(
            mine.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["a", "b", "c"]
        );
        assert_eq!(
            ordered(&rows, false, true)
                .iter()
                .map(|r| r.id.as_str())
                .collect::<Vec<_>>(),
            ["c"]
        );
        assert_eq!(
            position_changes(&mine[..2], "b", "a"),
            vec![("a".into(), 1)]
        );
        let max = parse(json(r#"[{"id":"x","computedTitle":"X","position":2147483647,"pinned":true,"resolvedAt":null,"lastActiveAt":"2"},{"id":"y","computedTitle":"Y","position":2147483647,"pinned":true,"resolvedAt":null,"lastActiveAt":"1"}]"#).unwrap()).unwrap();
        assert_eq!(
            position_changes(&ordered(&max, true, false), "y", "x"),
            vec![("y".into(), 0), ("x".into(), 1)]
        );
        for bad in [
            r#"[{"id":"a","computedTitle":"A","position":2.5,"pinned":true,"resolvedAt":null,"lastActiveAt":"1"}]"#,
            r#"[{"id":"a","computedTitle":"A","position":0,"pinned":true,"resolvedAt":1,"lastActiveAt":"1"}]"#,
            r#"[{"id":"a","computedTitle":"A","position":0,"pinned":true,"resolvedAt":null,"lastActiveAt":"1","need":"bogus"}]"#,
        ] {
            assert_eq!(parse(json(bad).unwrap()), Err(Failure::Other));
        }
        let serve = |resps: Vec<(&'static str, &'static str)>| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = l.local_addr().unwrap().port();
            let h = thread::spawn(move || {
                resps.into_iter().map(|(st, body)| {
                let (mut s, _) = l.accept().unwrap();
                let mut raw = Vec::new();
                loop {
                    let mut b = [0; 4096];
                    let n = s.read(&mut b).unwrap();
                    raw.extend_from_slice(&b[..n]);
                    if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                        let len = String::from_utf8_lossy(&raw[..i]).lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().parse::<usize>().unwrap())).unwrap_or(0);
                        if raw.len() >= i + 4 + len { break; }
                    }
                }
                write!(s, "HTTP/1.1 {st}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                String::from_utf8(raw).unwrap()
            }).collect::<Vec<_>>()
            });
            (
                Connection {
                    workspace: "w".into(),
                    boot: "b".into(),
                    endpoint: crate::local::Endpoint::Local(port),
                    key: "k".into(),
                },
                h,
            )
        };
        let client = Client::with_config(ClientConfig::new().proxy(ProxyConfig::None));
        let (link, h) = serve(vec![
            (
                "200 OK",
                r#"{"ok":true,"data":{"thread":{"id":"b","position":0}}}"#,
            ),
            (
                "200 OK",
                r#"{"ok":true,"data":{"thread":{"id":"a","position":1}}}"#,
            ),
            (
                "200 OK",
                r#"{"ok":true,"data":[{"id":"b","computedTitle":"B","pinned":true,"position":0,"resolvedAt":null,"lastActiveAt":"1"},{"id":"a","computedTitle":"A","pinned":true,"position":1,"resolvedAt":null,"lastActiveAt":"2"}]}"#,
            ),
        ]);
        let Output::Recent(out) = Query::Position(vec![("b".into(), 0), ("a".into(), 1)])
            .load(&client, &link)
            .unwrap()
        else {
            panic!()
        };
        let reqs = h.join().unwrap();
        assert!(
            reqs[0]
                .to_ascii_lowercase()
                .contains("x-hyperidle-thread-view: metadata")
        );
        assert!(
            reqs[0].contains(r#""position":0"#)
                && reqs[1].contains(r#""position":1"#)
                && reqs[2].contains(r#""mine":true"#)
                && out[0].id == "b"
        );
        let (link, h) = serve(vec![(
            "422 Unprocessable Content",
            r#"{"ok":false,"problems":[{"code":"not_found"}]}"#,
        )]);
        assert_eq!(
            Query::Position(vec![("b".into(), 0), ("a".into(), 1)]).load(&client, &link),
            Err(Failure::Denied)
        );
        assert_eq!(h.join().unwrap().len(), 1);
        for resolved in [false, true] {
            let response = if resolved {
                r#"{"ok":true,"data":{"thread":{"id":"b","resolvedAt":"now"}}}"#
            } else {
                r#"{"ok":true,"data":{"thread":{"id":"b","resolvedAt":null}}}"#
            };
            let (link, h) = serve(vec![
                ("200 OK", response),
                ("200 OK", r#"{"ok":true,"data":[]}"#),
            ]);
            assert!(matches!(
                Query::Archive("b".into(), resolved).load(&client, &link),
                Ok(Output::Recent(_))
            ));
            let reqs = h.join().unwrap();
            assert!(
                reqs[0]
                    .to_ascii_lowercase()
                    .contains("x-hyperidle-thread-view: metadata")
                    && reqs[0].ends_with(&format!(r#"{{"id":"b","resolved":{resolved}}}"#))
            );
        }
        let mut st = state();
        st.reader.recent = (0..25)
            .map(|i| Item {
                id: format!("t{i}"),
                title: format!("T{i}"),
                position: i,
                pinned: i < 2,
                archived: i >= 2,
                at: format!("{i:02}"),
                need: None,
            })
            .collect();
        let mut rt = rune::Runtime::new(
            st,
            |s, _| view(s, &s.reader.recent),
            (800., 1600.),
            rune::Env::new(false, 2.),
        );
        let click = |rt: &mut rune::Runtime<State>, k: &str| {
            rt.frame(0.);
            let (x, y) = rt.find(k).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.);
        };
        rt.update(|s, _| {
            s.status = Ok(crate::app::Session {
                link: link.clone(),
                user: "me".into(),
            });
            s.reader.recent[1].need = Some("Needs review");
        });
        rt.frame(1.);
        assert!(rt.find("archive-t0").is_some() && rt.find("archive-t1").is_none());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("Needs review"))
        );
        click(&mut rt, "order-archived");
        assert!(
            rt.state.reader.ordering.archived
                && rt.find("thread-t24").is_some()
                && rt.find("archive-t24").is_some()
                && rt.find("thread-t0").is_none()
        );
        click(&mut rt, "order-next");
        assert_eq!(rt.state.reader.ordering.page, 1);
        click(&mut rt, "order-prev");
        assert_eq!(rt.state.reader.ordering.page, 0);
        click(&mut rt, "order-mine");
        assert!(rt.find("move-up-t1").is_some() && rt.state.reader.thread_id().is_none());
        rt.update(|s, tx| {
            let (r, rx) = mpsc::channel();
            r.send(Err(Failure::Denied)).unwrap();
            s.reader.pending = Some((Query::Position(vec![("t1".into(), 0)]), rx));
            assert!(s.poll_reader(tx));
        });
        assert!(
            rt.state.reader.ordering.mine
                && rt.state.reader.recent.len() == 25
                && rt.state.reader.has_notice()
        );
        rt.update(|s, tx| {
            let (r, rx) = mpsc::channel();
            r.send(Ok(Output::Recent(Vec::new()))).unwrap();
            s.reader.pending = Some((Query::Recent, rx));
            assert!(s.poll_reader(tx));
        });
        assert!(rt.state.reader.ordering.mine && !rt.state.reader.has_notice());
    }

    fn row(id: &str, archived: bool, need: Option<&'static str>) -> Item {
        Item {
            id: id.into(),
            title: id.into(),
            position: 0,
            pinned: false,
            archived,
            at: id.into(),
            need,
        }
    }

    type Rt = rune::Runtime<State>;

    fn press(rt: &mut Rt, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} not shown"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.);
    }

    fn focus(rt: &Rt) -> Option<String> {
        rt.elements().into_iter().find(|e| e.focused)?.key
    }

    fn home(rows: Vec<Item>, user: &str) -> (Rt, mpsc::Receiver<crate::app::Command>) {
        let (commands, sent) = mpsc::channel();
        let mut st = state();
        st.status = Ok(crate::app::Session {
            link: Connection {
                workspace: "w".into(),
                boot: "b".into(),
                endpoint: crate::local::Endpoint::Local(1),
                key: "k".into(),
            },
            user: user.into(),
        });
        st.commands = Some(commands);
        st.reader.recent = rows;
        let mut rt = rune::Runtime::new(st, crate::view, (900., 900.), rune::Env::new(false, 2.));
        rt.frame(0.);
        (rt, sent)
    }

    fn sent_archive(
        sent: &mpsc::Receiver<crate::app::Command>,
    ) -> Option<(String, bool, crate::reader::Reply)> {
        sent.try_iter().find_map(|command| match command {
            crate::app::Command::Read(_, Query::Archive(id, resolved), reply) => {
                Some((id, resolved, reply))
            }
            _ => None,
        })
    }

    #[test]
    fn list_clicks_archive_and_reopen_then_show_the_confirmed_rows() {
        let (mut rt, sent) = home(
            vec![
                row("a", false, None),
                row("b", true, Some("Needs input")),
                row("c", true, None),
            ],
            "me",
        );
        assert!(rt.find("archive-b").is_none() && rt.find("archive-c").is_none());
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.text.as_deref() == Some("Needs input"))
        );
        press(&mut rt, "archive-a");
        let (id, resolved, reply) = sent_archive(&sent).expect("archive sent");
        assert_eq!((id.as_str(), resolved), ("a", true));
        press(&mut rt, "archive-a");
        assert!(sent_archive(&sent).is_none(), "one change at a time");
        reply
            .send(Ok(Output::Recent(vec![
                row("a", true, None),
                row("c", true, None),
            ])))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_reader(tx)));
        rt.frame(0.);
        assert!(rt.find("thread-a").is_none());
        assert_eq!(focus(&rt).as_deref(), Some("order-inbox"));

        press(&mut rt, "order-archived");
        press(&mut rt, "archive-a");
        let (id, resolved, reply) = sent_archive(&sent).expect("reopen sent");
        assert_eq!((id.as_str(), resolved), ("a", false));
        // Moving on while the change is in flight keeps the new focus.
        rt.update(|_, tx| tx.focus("open-find", false));
        rt.frame(0.);
        reply
            .send(Ok(Output::Recent(vec![
                row("a", false, None),
                row("c", true, None),
            ])))
            .unwrap();
        rt.update(|s, tx| assert!(s.poll_reader(tx)));
        rt.frame(0.);
        assert!(rt.find("thread-a").is_none() && rt.find("thread-c").is_some());
        assert_eq!(focus(&rt).as_deref(), Some("open-find"));

        press(&mut rt, "archive-c");
        let (.., reply) = sent_archive(&sent).expect("reopen sent");
        reply.send(Err(Failure::Denied)).unwrap();
        rt.update(|s, tx| assert!(s.poll_reader(tx)));
        rt.frame(0.);
        assert!(rt.find("thread-c").is_some() && rt.state.reader.has_notice());
        assert_eq!(focus(&rt).as_deref(), Some("archive-c"));
        assert!(sent_archive(&sent).is_none(), "no blind retry");
    }

    #[test]
    fn background_refresh_keeps_the_archive_button_usable() {
        let (mut rt, sent) = home(vec![row("a", false, None)], "me");
        rt.update(|_, tx| tx.focus("archive-a", true));
        rt.frame(0.);
        assert_eq!(focus(&rt).as_deref(), Some("archive-a"));
        rt.update(|s, tx| {
            s.poll_reader(tx);
            assert!(matches!(s.reader.pending, Some((Query::Recent, _))));
        });
        rt.frame(0.);
        assert_eq!(focus(&rt).as_deref(), Some("archive-a"));
        press(&mut rt, "archive-a");
        assert!(sent_archive(&sent).is_some());
        assert!(matches!(
            rt.state.reader.pending,
            Some((Query::Archive(..), _))
        ));
    }

    #[test]
    fn refresh_that_reorders_rows_keeps_focus() {
        let (mut rt, _sent) = home(vec![row("a", false, None)], "me");
        rt.update(|_, tx| tx.focus("archive-a", true));
        rt.frame(0.);
        rt.update(|s, _| s.reader.recent.push(row("b", false, None)));
        rt.frame(0.);
        rt.frame(1.);
        assert!(rt.find("thread-b").unwrap().1 < rt.find("thread-a").unwrap().1);
        assert_eq!(focus(&rt).as_deref(), Some("archive-a"));
    }

    #[test]
    fn stale_or_unbound_clicks_do_not_archive() {
        let (rt, _) = home(vec![row("a", false, None)], "");
        assert!(rt.find("archive-a").is_none());
        let changes: [(&str, fn(&mut State)); 8] = [
            ("need appeared", |s| s.reader.recent[0].need = Some("Stuck")),
            ("row moved", |s| {
                s.reader.recent.insert(0, row("z", false, None))
            }),
            ("already archived", |s| s.reader.recent[0].archived = true),
            ("other tab", |s| s.reader.ordering.archived = true),
            ("other page", |s| s.reader.ordering.page = 1),
            ("other account", |s| {
                s.status.as_mut().ok().unwrap().user = "other".into()
            }),
            ("offline", |s| s.status = Err("")),
            ("other screen", |s| s.you.open = true),
        ];
        for (name, change) in changes {
            let (mut rt, sent) = home(vec![row("a", false, None)], "me");
            let (x, y) = rt.find("archive-a").unwrap();
            // State moves on, but the painted button is still the old one.
            change(&mut rt.state);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.);
            assert!(sent_archive(&sent).is_none(), "{name}");
        }
    }
}
