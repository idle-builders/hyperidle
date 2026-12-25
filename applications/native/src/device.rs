use super::{
    Client, INK, MUTED, Pending, Request, Session, State, Value, navigation, object, string,
};
use crate::design::controls::{Css, button};
use rune::{Color, El, FileDialogOptions, Tx, col, text};
use std::{
    collections::HashSet,
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

const OFFLINE: &str = "Couldn’t reach this device’s runner. Refresh to check again.";
const MAX_REQUEST_LINE: usize = 8192;
const MAX_REPLY: u64 = 1024 * 1024;

enum Action {
    Refresh,
    Take,
    Add(String),
    Remove(String),
}

#[derive(Debug, PartialEq, Eq)]
struct Folder {
    name: String,
    path: String,
    missing: bool,
}

struct Snapshot {
    held: bool,
    moved: bool,
    folders: Option<Vec<Folder>>,
    notice: Option<&'static str>,
}

fn valid_boot(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        })
}

fn call(
    profile: &Path,
    boot: &str,
    agent: &str,
    kind: &str,
    extra: Option<(&str, &str)>,
) -> Option<Value> {
    if !valid_boot(boot) || agent.is_empty() || agent.len() > 512 {
        return None;
    }
    let req = crate::draft::new_key().ok()?;
    let fields = [
        ("type", kind.into()),
        ("agentId", agent.into()),
        ("reqId", req.as_str().into()),
    ];
    let mut body = object(fields);
    if let (Value::Object(map), Some((key, value))) = (&mut body, extra) {
        map.push((key.into(), value.into()));
    }
    let payload = format!("{body}\n");
    if payload.len() > MAX_REQUEST_LINE {
        return None;
    }
    let mut socket = UnixStream::connect(profile.join("host.sock")).ok()?;
    socket
        .set_read_timeout(Some(Duration::from_secs(15)))
        .ok()?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .ok()?;
    let mut frame = String::with_capacity(4 + 36 + payload.len());
    frame.push_str("call");
    frame.push_str(boot);
    frame.push_str(&payload);
    socket.write_all(frame.as_bytes()).ok()?;
    let mut line = String::new();
    socket.take(MAX_REPLY + 1).read_to_string(&mut line).ok()?;
    if line.len() as u64 > MAX_REPLY {
        return None;
    }
    let response = crate::local::json(&line)?;
    (string(&response, "reqId") == Some(req.as_str())).then_some(response)
}

fn parse_state(reply: Option<Value>) -> Option<(bool, bool)> {
    let reply = reply?;
    if string(&reply, "type") != Some("state") {
        return None;
    }
    Some((
        reply.get("held")?.as_bool()?,
        reply.get("movedAway")?.as_bool()?,
    ))
}

fn parse_folders(reply: Option<Value>) -> Option<Vec<Folder>> {
    let reply = reply?;
    if string(&reply, "type") != Some("folders") {
        return None;
    }
    let rows = reply.get("data")?.as_array()?;
    let mut seen = HashSet::new();
    let mut folders = Vec::with_capacity(rows.len());
    for item in rows {
        let name = string(item, "name")?;
        let path = string(item, "path")?;
        if name.is_empty() || path.is_empty() || !seen.insert(name.to_owned()) {
            return None;
        }
        let missing = match item.get("isMissing") {
            None => false,
            Some(v) => v.as_bool()?,
        };
        folders.push(Folder {
            name: name.to_owned(),
            path: path.to_owned(),
            missing,
        });
    }
    Some(folders)
}

fn folder_change_notice(reply: Option<Value>) -> Option<&'static str> {
    let data = reply
        .as_ref()
        .filter(|r| string(r, "type") == Some("folders"))
        .and_then(|r| r.get("data"));
    match data.and_then(|d| d.get("ok")).and_then(Value::as_bool) {
        Some(true) => None,
        Some(false) => Some(match data.and_then(|d| string(d, "code")) {
            Some("CONFLICT") => "That folder name is already in use.",
            Some("INVALID_NAME" | "RESERVED_NAME") => "This folder name can’t be used here.",
            Some("SOURCE_NOT_FOUND" | "SOURCE_NOT_DIRECTORY") => {
                "Folder unavailable. Choose another folder."
            }
            Some("NOT_FOUND") => "That linked folder is no longer listed.",
            Some("NOT_A_SYMLINK") => "Only linked folders can be unlinked.",
            _ => "Couldn’t confirm the change. Check the folder list.",
        }),
        None => Some("Couldn’t confirm the change. Check the folder list."),
    }
}

fn update(profile: &Path, boot: &str, agent: &str, action: Action) -> navigation::Result<Snapshot> {
    let send = |kind, extra| call(profile, boot, agent, kind, extra);
    let mut notice = match &action {
        Action::Add(path) => folder_change_notice(send("folder_add", Some(("path", path)))),
        Action::Remove(name) => folder_change_notice(send("folder_remove", Some(("name", name)))),
        _ => None,
    };
    let (held, moved) = if matches!(action, Action::Take) {
        parse_state(send("take", None))
    } else {
        None
    }
    .or_else(|| parse_state(send("state", None)))
    .ok_or(OFFLINE)?;
    if !held && matches!(action, Action::Take) {
        notice = Some("Couldn’t assign this agent to this runner.");
    }
    let folders = if held {
        parse_folders(send("folder_list", None))
    } else {
        Some(vec![])
    };
    Ok(Snapshot {
        held,
        moved,
        folders,
        notice,
    })
}

struct Device(PathBuf, String, Action);
impl Request for Device {
    type Output = (String, Snapshot);
    fn run(self, _: &Client, session: &Session) -> navigation::Result<Self::Output> {
        let snap = update(&self.0, &session.link.boot, &self.1, self.2)?;
        Ok((self.1, snap))
    }
}

#[derive(Default)]
pub(super) struct Panel {
    pending: Option<Pending<(String, Snapshot)>>,
    target: Option<String>,
    current: Option<Snapshot>,
    error: Option<&'static str>,
    picking: bool,
    generation: Arc<()>,
}

impl Panel {
    pub(super) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(super) fn poll(&mut self, selected: Option<&str>, has_detail: bool) -> bool {
        let Some(result) = Pending::poll(&mut self.pending, OFFLINE) else {
            return false;
        };
        let target = self.target.take();
        if !has_detail || selected != target.as_deref() {
            self.reset();
            return true;
        }
        match result {
            Ok((agent, data)) if selected == Some(agent.as_str()) => {
                self.current = Some(data);
                self.error = None;
            }
            Ok(_) => self.reset(),
            Err(e) => {
                self.current = None;
                self.error = Some(e);
            }
        }
        true
    }
}

fn active_agent(s: &mut State) -> Option<String> {
    if !s.people_ready() {
        return None;
    }
    let p = &s.navigation.people;
    if p.detail.is_none()
        || p.inspecting.is_some()
        || p.saving_team.is_some()
        || p.detail_notice.is_some()
    {
        return None;
    }
    let agent = p.selected.as_deref()?;
    p.rows
        .iter()
        .any(|r| r.agent && r.id == agent)
        .then(|| agent.to_owned())
}

fn request(s: &mut State, action: Action) {
    let Some(agent) = active_agent(s) else {
        return;
    };
    let p = &mut s.navigation.people;
    if p.device.pending.is_some() {
        return;
    }
    p.device.reset();
    if let (Ok(session), Some(commands)) = (&s.status, &s.commands) {
        p.device.pending = navigation::dispatch(
            commands,
            session,
            Device(s.profile.clone(), agent.clone(), action),
        );
    }
    if p.device.pending.is_some() {
        p.device.target = Some(agent);
    } else {
        p.device.error = Some(OFFLINE);
    }
}

fn pick(s: &mut State, tx: &mut Tx) {
    let Some(agent) = active_agent(s) else {
        return;
    };
    let p = &mut s.navigation.people;
    if p.device.pending.is_some() || p.device.picking {
        return;
    }
    p.device.picking = true;
    p.device.error = None;
    if let Some(current) = &mut p.device.current {
        current.notice = None;
    }
    let active = Arc::downgrade(&p.device.generation);
    tx.open_folder(
        FileDialogOptions {
            title: "Link a folder".into(),
            ..Default::default()
        },
        move |s: &mut State, result, _| {
            if active.upgrade().is_none() {
                return;
            }
            if active_agent(s).as_deref() != Some(agent.as_str()) {
                return;
            }
            s.navigation.people.device.picking = false;
            if s.navigation.people.device.pending.is_some() {
                return;
            }
            match result {
                Ok(Some(path)) if path.is_absolute() && path.to_str().is_some() => {
                    request(s, Action::Add(path.to_string_lossy().into_owned()));
                }
                Ok(None) => {}
                _ => s.navigation.people.device.error = Some("Couldn’t open that folder."),
            }
        },
    );
}

pub(super) fn view(p: &Panel) -> El {
    let ink = Color::srgb(INK);
    let muted = Color::srgb(MUTED);
    if p.pending.is_some() {
        return text("Checking this device…")
            .key("device-loading")
            .color(muted)
            .wrap();
    }
    let mut body = col().w_full().gap(6.);
    if let Some(e) = p.error {
        body = body.child(text(e).key("device-error").color(muted).wrap());
    }
    if let Some(data) = &p.current {
        if let Some(e) = data.notice {
            body = body.child(text(e).key("device-notice").color(muted).wrap());
        }
        if data.held {
            body = body
                .child(
                    text("Assigned to this runner")
                        .key("device-status")
                        .color(ink)
                        .wrap(),
                )
                .child(
                    button("device-add", "Link a folder…")
                        .off(p.picking)
                        .focusable(!p.picking)
                        .on_press(pick),
                );
            match &data.folders {
                Some(folders) if folders.is_empty() => {
                    body = body.child(
                        text("No linked folders")
                            .key("device-folders-empty")
                            .color(muted)
                            .wrap(),
                    );
                }
                Some(folders) => {
                    for item in folders {
                        let tag = if item.missing { " (missing)" } else { "" };
                        let name = item.name.clone();
                        body = body
                            .child(
                                text(format!("{} · {}{tag}", item.name, item.path))
                                    .key(format!("device-folder-{}", item.name))
                                    .color(ink)
                                    .wrap(),
                            )
                            .child(
                                button(format!("device-remove-{name}"), &format!("Unlink {name}"))
                                    .on_press(move |s: &mut State| {
                                        request(s, Action::Remove(name.clone()))
                                    }),
                            );
                    }
                }
                None => {
                    body = body.child(
                        text("Couldn’t load linked folders. Refresh to try again.")
                            .key("device-folders-error")
                            .color(muted)
                            .wrap(),
                    );
                }
            }
        } else {
            body = body
                .child(
                    text(if data.moved {
                        "Assigned to another runner"
                    } else {
                        "Not assigned to this runner"
                    })
                    .key("device-status")
                    .color(ink)
                    .wrap(),
                )
                .child(
                    button("device-take", "Assign to this runner")
                        .on_press(|s: &mut State| request(s, Action::Take)),
                );
        }
    }
    body.child(
        button(
            "device-refresh",
            if p.current.is_some() || p.error.is_some() {
                "Refresh device status"
            } else {
                "Runner and folders"
            },
        )
        .on_press(|s: &mut State| request(s, Action::Refresh)),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        app::Command,
        local::Connection,
        navigation::Destination,
        people::{Person, tests::state_with},
    };
    use rune::{Env, FileDialogKind, Runtime};
    use std::{
        io::{BufRead, BufReader},
        os::unix::net::UnixListener,
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
    };

    const BOOT: &str = "12345678-1234-1234-1234-123456789abc";

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path =
                PathBuf::from("/tmp").join(format!("hi-d-{}-{}-{n}", std::process::id(), tag));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn device_session(user: &str) -> Session {
        Session {
            link: Connection {
                workspace: "ws-1".into(),
                boot: BOOT.into(),
                endpoint: crate::local::Endpoint::Local(1),
                key: "top-secret-api-key".into(),
            },
            user: user.into(),
        }
    }

    #[test]
    fn lost_take_reads_back_and_rejects_unrelated_response() {
        let root = TempDir::new("lost");
        let listener = UnixListener::bind(root.path().join("host.sock")).unwrap();
        let host = std::thread::spawn(move || {
            for kind in ["take", "state", "folder_list", "state"] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&mut socket).read_line(&mut line).unwrap();
                assert!(!line.contains("top-secret-api-key"));
                let req =
                    crate::local::json(line.strip_prefix(&format!("call{BOOT}")).unwrap()).unwrap();
                assert_eq!(string(&req, "type"), Some(kind));
                assert_eq!(string(&req, "agentId"), Some("bot"));
                let id = string(&req, "reqId").unwrap();
                match kind {
                    "take" => continue,
                    "state" => write!(
                        socket,
                        r#"{{"type":"state","held":true,"movedAway":false,"reqId":"{id}"}}"#
                    )
                    .unwrap(),
                    _ => write!(
                        socket,
                        r#"{{"type":"folders","data":[{{"name":"repo","path":"/repo"}}],"reqId":"{id}"}}"#
                    )
                    .unwrap(),
                }
                if kind == "folder_list" {
                    break;
                }
            }
            let (mut socket, _) = listener.accept().unwrap();
            let mut header = [0; 40];
            socket.read_exact(&mut header).unwrap();
            socket
                .write_all(br#"{"type":"state","held":true,"movedAway":false,"reqId":"old"}"#)
                .unwrap();
        });
        let current = update(root.path(), BOOT, "bot", Action::Take).unwrap();
        assert!(current.held && !current.moved);
        assert!(update(root.path(), BOOT, "bot", Action::Refresh).is_err());
        host.join().unwrap();
    }

    #[test]
    fn malformed_take_reloads_state_and_bad_boot_never_connects() {
        let root = TempDir::new("malformed");
        let listener = UnixListener::bind(root.path().join("host.sock")).unwrap();
        // Invalid boot length must fail before touching the socket.
        assert!(call(root.path(), "short-boot", "bot", "state", None).is_none());

        let host = std::thread::spawn(move || {
            // 1. Malformed `take` reply (missing `movedAway`) must trigger `state` reload, then `folder_list` error still preserves held=true.
            for (want_kind, reply) in [
                ("take", r#"{"type":"state","held":true,"reqId":"ID"}"#),
                (
                    "state",
                    r#"{"type":"state","held":true,"movedAway":false,"reqId":"ID"}"#,
                ),
                ("folder_list", r#"{"type":"error","reqId":"ID"}"#),
            ] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&mut socket).read_line(&mut line).unwrap();
                let req =
                    crate::local::json(line.strip_prefix(&format!("call{BOOT}")).unwrap()).unwrap();
                assert_eq!(string(&req, "type"), Some(want_kind));
                let id = string(&req, "reqId").unwrap();
                socket
                    .write_all(reply.replace("ID", id).as_bytes())
                    .unwrap();
            }
        });
        let snap = update(root.path(), BOOT, "bot", Action::Take).unwrap();
        assert!(snap.held && !snap.moved && snap.folders.is_none());
        host.join().unwrap();

        // Folder error mapping and duplicate/malformed folder_list rejection.
        assert_eq!(
            folder_change_notice(crate::local::json(
                r#"{"type":"folders","data":{"ok":false,"code":"CONFLICT"}}"#
            )),
            Some("That folder name is already in use.")
        );
        assert_eq!(
            folder_change_notice(crate::local::json(
                r#"{"type":"folders","data":{"ok":false,"code":"NOT_A_SYMLINK"}}"#
            )),
            Some("Only linked folders can be unlinked.")
        );
        assert_eq!(
            folder_change_notice(crate::local::json(
                r#"{"type":"folders","data":{"code":"CONFLICT"}}"#
            )),
            Some("Couldn’t confirm the change. Check the folder list.")
        );
        assert!(
            parse_folders(crate::local::json(
                r#"{"type":"folders","data":[{"name":"dup","path":"/a"},{"name":"dup","path":"/b"}]}"#
            ))
            .is_none()
        );
        assert_eq!(
            parse_folders(crate::local::json(
                r#"{"type":"folders","data":[{"name":"gone","path":"/tmp/gone","isMissing":true,"key":"strip"}]}"#
            )),
            Some(vec![Folder {
                name: "gone".into(),
                path: "/tmp/gone".into(),
                missing: true,
            }])
        );
    }

    #[test]
    fn rune_ui_device_lifecycle_picker_unlink_and_stale_callbacks() {
        let root = TempDir::new("ui");
        let space = root.path().join("space");
        std::fs::create_dir(&space).unwrap();
        let target_repo = root.path().join("repo");
        std::fs::create_dir(&target_repo).unwrap();
        let keep_file = target_repo.join("keep.txt");
        std::fs::write(&keep_file, "do-not-delete").unwrap();

        let listener = UnixListener::bind(root.path().join("host.sock")).unwrap();
        let space_srv = space.clone();
        let host = std::thread::spawn(move || {
            let mut held = false;
            let mut moved_away = true;
            let mut take_once_dropped = false;
            loop {
                let Ok((mut socket, _)) = listener.accept() else {
                    break;
                };
                let mut line = String::new();
                if BufReader::new(&mut socket)
                    .read_line(&mut line)
                    .unwrap_or(0)
                    == 0
                {
                    continue;
                }
                assert!(!line.contains("top-secret-api-key"));
                let Some(json_part) = line.strip_prefix(&format!("call{BOOT}")) else {
                    continue;
                };
                let req = crate::local::json(json_part).unwrap();
                let kind = string(&req, "type").unwrap();
                let id = string(&req, "reqId").unwrap();
                if kind == "stop_test" {
                    break;
                }
                assert_eq!(string(&req, "agentId"), Some("mira"));
                match kind {
                    "state" => {
                        write!(
                            socket,
                            r#"{{"type":"state","held":{held},"movedAway":{moved_away},"reqId":"{id}"}}"#
                        )
                        .unwrap();
                    }
                    "take" => {
                        held = true;
                        moved_away = false;
                        if !take_once_dropped {
                            take_once_dropped = true;
                            continue;
                        }
                        write!(
                            socket,
                            r#"{{"type":"state","held":{held},"movedAway":{moved_away},"reqId":"{id}"}}"#
                        )
                        .unwrap();
                    }
                    "folder_list" => {
                        let mut items = Vec::new();
                        for entry in std::fs::read_dir(&space_srv).unwrap().flatten() {
                            let name = entry.file_name().to_string_lossy().into_owned();
                            let dest = std::fs::read_link(entry.path()).unwrap();
                            items.push(format!(
                                r#"{{"name":"{name}","path":"{}","isMissing":false,"key":"strip-me"}}"#,
                                dest.display()
                            ));
                        }
                        write!(
                            socket,
                            r#"{{"type":"folders","data":[{}],"reqId":"{id}"}}"#,
                            items.join(",")
                        )
                        .unwrap();
                    }
                    "folder_add" => {
                        let path = PathBuf::from(string(&req, "path").unwrap());
                        let name = path.file_name().unwrap().to_string_lossy().into_owned();
                        std::os::unix::fs::symlink(&path, space_srv.join(&name)).unwrap();
                        write!(
                            socket,
                            r#"{{"type":"folders","data":{{"ok":true}},"reqId":"{id}"}}"#
                        )
                        .unwrap();
                    }
                    "folder_remove" => {
                        let name = string(&req, "name").unwrap();
                        let link = space_srv.join(name);
                        assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
                        std::fs::remove_file(&link).unwrap();
                        write!(
                            socket,
                            r#"{{"type":"folders","data":{{"ok":true}},"reqId":"{id}"}}"#
                        )
                        .unwrap();
                    }
                    other => panic!("unexpected kind {other}"),
                }
            }
        });

        let (commands, jobs) = mpsc::channel();
        let s1 = device_session("ada");
        let state = state_with(
            root.path().to_path_buf(),
            Ok(s1.clone()),
            commands,
            Default::default(),
        );
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        let client = Client::new();
        let find_el = |r: &Runtime<State>, key: &str| {
            r.elements()
                .into_iter()
                .find(|e| !e.exiting && e.key.as_deref() == Some(key))
        };

        // Open People and seed rows directly.
        rt.update(|s, tx| s.open_people(tx));
        let _ = jobs.try_recv().unwrap();
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            p.browse = None;
            p.rows = vec![
                Person {
                    id: "ada".into(),
                    name: "Ada".into(),
                    agent: false,
                    teams: vec![],
                },
                Person {
                    id: "mira".into(),
                    name: "Mira".into(),
                    agent: true,
                    teams: vec![],
                },
                Person {
                    id: "nova".into(),
                    name: "Nova".into(),
                    agent: true,
                    teams: vec![],
                },
            ];
            p.selected = Some("ada".into());
            p.detail = Some("Name: Ada".into());
        });
        rt.frame(1. / 60.);
        assert!(find_el(&rt, "device-refresh").is_none());

        // Inspect agent Mira: accessible "Runner and folders" button appears.
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            p.selected = Some("mira".into());
            p.detail = Some("Name: Mira".into());
        });
        rt.frame(1. / 60.);
        let refresh = find_el(&rt, "device-refresh").unwrap();
        assert_eq!(refresh.role, "button");
        assert_eq!(
            refresh.accessible_name.as_deref(),
            Some("Runner and folders")
        );
        assert!(refresh.focusable && !refresh.disabled);

        // 1. Refresh -> held=false, movedAway=true -> shows accessible Assign to this runner button.
        rt.click("device-refresh");
        rt.frame(1. / 60.);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client, &s1, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        let take_btn = find_el(&rt, "device-take").unwrap();
        assert_eq!(take_btn.role, "button");
        assert_eq!(
            take_btn.accessible_name.as_deref(),
            Some("Assign to this runner")
        );
        assert!(take_btn.focusable && !take_btn.disabled);

        // 2. Click Assign to this runner (first take drops -> reloads state held=true -> folder_list []).
        rt.click("device-take");
        rt.frame(1. / 60.);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client, &s1, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        let add_btn = find_el(&rt, "device-add").unwrap();
        assert_eq!(add_btn.role, "button");
        assert_eq!(add_btn.accessible_name.as_deref(), Some("Link a folder…"));
        assert!(add_btn.focusable && !add_btn.disabled);
        assert!(find_el(&rt, "device-folders-empty").is_some());

        // 3. Click Link a folder… -> picker opens and button is disabled while open; cancel re-enables.
        rt.click("device-add");
        rt.frame(1. / 60.);
        let (kind, opts) = rt.file_dialog().expect("folder picker open");
        assert_eq!(kind, FileDialogKind::Folder);
        assert_eq!(opts.title, "Link a folder");
        let add_while_picking = find_el(&rt, "device-add").unwrap();
        assert!(add_while_picking.disabled && !add_while_picking.focusable);
        rt.resolve_file_dialog(None).unwrap();
        rt.frame(1. / 60.);
        assert!(jobs.try_recv().is_err());
        let add_after_cancel = find_el(&rt, "device-add").unwrap();
        assert!(!add_after_cancel.disabled && add_after_cancel.focusable);

        // 4. Pick real folder -> links symlink -> shows accessible Unlink repo button.
        rt.click("device-add");
        rt.frame(1. / 60.);
        rt.resolve_file_dialog(Some(target_repo.clone())).unwrap();
        rt.frame(1. / 60.);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client, &s1, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        let unlink_btn = find_el(&rt, "device-remove-repo").unwrap();
        assert_eq!(unlink_btn.role, "button");
        assert_eq!(unlink_btn.accessible_name.as_deref(), Some("Unlink repo"));
        assert!(unlink_btn.focusable && !unlink_btn.disabled);
        assert!(space.join("repo").symlink_metadata().unwrap().is_symlink());

        // 5. Click Unlink repo -> removes symlink ONLY, real folder & keep.txt stay intact.
        rt.click("device-remove-repo");
        rt.frame(1. / 60.);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client, &s1, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(find_el(&rt, "device-remove-repo").is_none());
        assert!(find_el(&rt, "device-folders-empty").is_some());
        assert_eq!(
            std::fs::read_to_string(&keep_file).unwrap(),
            "do-not-delete"
        );

        // 6. Stale callback after switching to another agent (inspect_person) is ignored and Mira's state is cleared.
        rt.click("device-add");
        rt.frame(1. / 60.);
        assert!(rt.file_dialog().is_some());
        rt.update(|s, tx| s.inspect_person("nova".into(), tx));
        let _ = jobs.try_recv().unwrap(); // Inspect(nova)
        rt.update(|s, _| {
            s.navigation.people.inspecting = None;
            s.navigation.people.detail = Some("Name: Nova".into());
        });
        rt.frame(1. / 60.);
        assert!(
            find_el(&rt, "device-add").is_none(),
            "Mira's device state leaked onto Nova"
        );
        rt.resolve_file_dialog(Some(target_repo.clone())).unwrap();
        rt.frame(1. / 60.);
        assert!(
            jobs.try_recv().is_err(),
            "stale picker callback dispatched for Nova"
        );

        // 7. Pending device request is cancelled on close_detail; unverified worker refuses socket access.
        rt.click("device-refresh");
        rt.frame(1. / 60.);
        let Command::Screen(_, cancelled_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        rt.update(|s, tx| s.close_detail(tx));
        cancelled_job(&client, &s1, &|| {
            panic!("cancelled device job must not run")
        });

        // 7b. Unverified session fails before touching host.sock.
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            p.selected = Some("nova".into());
            p.detail = Some("Name: Nova".into());
        });
        rt.frame(1. / 60.);
        rt.click("device-refresh");
        rt.frame(1. / 60.);
        let Command::Screen(_, unverified_job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        unverified_job(&client, &s1, &|| false);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        assert!(find_el(&rt, "device-error").is_some());

        // 7c. search_people invalidates an open picker and resets device state.
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            p.selected = Some("mira".into());
            p.detail = Some("Name: Mira".into());
            p.device.reset();
        });
        rt.frame(1. / 60.);
        rt.click("device-refresh");
        rt.frame(1. / 60.);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client, &s1, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        rt.click("device-add");
        rt.frame(1. / 60.);
        assert!(rt.file_dialog().is_some());
        rt.update(|s, _| s.search_people());
        let _ = jobs.try_recv().unwrap(); // Browse
        rt.resolve_file_dialog(Some(target_repo.clone())).unwrap();
        rt.frame(1. / 60.);
        assert!(jobs.try_recv().is_err());

        // 8. Session change before picker resolves suspends People and ignores callback.
        rt.update(|s, _| {
            let p = &mut s.navigation.people;
            p.browse = None;
            p.rows = vec![Person {
                id: "mira".into(),
                name: "Mira".into(),
                agent: true,
                teams: vec![],
            }];
            p.selected = Some("mira".into());
            p.detail = Some("Name: Mira".into());
        });
        rt.frame(1. / 60.);
        rt.click("device-refresh");
        rt.frame(1. / 60.);
        let Command::Screen(_, job) = jobs.try_recv().unwrap() else {
            panic!()
        };
        job(&client, &s1, &|| true);
        rt.update(|s, tx| assert!(s.poll_screen(tx)));
        rt.frame(1. / 60.);
        rt.click("device-add");
        rt.frame(1. / 60.);
        rt.state.status = Ok(device_session("other-user"));
        rt.resolve_file_dialog(Some(target_repo.clone())).unwrap();
        rt.frame(1. / 60.);
        assert_eq!(rt.state.navigation.destination, Destination::Home);
        assert!(jobs.try_recv().is_err());

        // Shut down mock host cleanly.
        let _ = call(root.path(), BOOT, "mira", "stop_test", None);
        host.join().unwrap();
    }
}
