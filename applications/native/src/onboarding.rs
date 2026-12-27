use crate::design::controls::{Css, accent, button, fact_switch, input};
use crate::design::{marks::meta, splash, theme};
use crate::{State, failure, local::WindowLock, workspaces::discover};
use hyperidle_connect::{Account, Error, Login};
use hyperidle_domain::startup::StartFailure;
use hyperidle_login::{self as login, Login as AtLogin};
use rune::{Cx, El, ScrollSpec, TextStyle, Tx, Waker, col, text};
use std::{
    fs,
    io::{ErrorKind, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

#[cfg(test)]
#[path = "onboarding_review_tests.rs"]
mod review_tests;

const ADDRESS: &str = "That is not a server address.";
const OPEN: &str = "Couldn’t open this workspace. Check its location and try again.";
const JOIN: &str = "Couldn’t sign in. Check the address and try again.";
const CHOICE: &str = "Couldn’t save this choice. Try again.";
type Result<T> = std::result::Result<T, &'static str>;

enum Step {
    Choose,
    Address,
    SigningIn(oneshot::Sender<()>),
    Company(oneshot::Sender<()>, oneshot::Sender<String>),
    Opening,
    Stopping,
    SigningOut,
}
enum Update {
    Company(oneshot::Sender<String>),
    Joined(Account),
    Opened(PathBuf, WindowLock),
    Stopped(PathBuf),
    /// The workspace did not start, for a reason the old app had a message for.
    Failed(PathBuf, StartFailure),
    /// Another window has it, and was brought forward.
    Elsewhere,
}
#[derive(PartialEq)]
struct Workspace {
    name: String,
    path: PathBuf,
    running: bool,
    joined: Option<(String, hyperidle_profile::Identity)>,
    signed_out: bool,
}

fn list(root: &Path) -> Vec<Workspace> {
    discover(root)
        .into_iter()
        .map(|(name, path)| {
            let running = hyperidle_menu::locked(&path.join("host.lock"));
            let joined = crate::local::marker(&path)
                .zip(hyperidle_profile::joined_identity(&path).ok().flatten());
            Workspace {
                signed_out: joined.is_some() && path.join("signed-out").symlink_metadata().is_ok(),
                joined,
                name,
                path,
                running,
            }
        })
        .collect()
}

/// One choice for this Mac. Every workspace's runner looks for this file beside its profile.
fn awake(root: &Path) -> bool {
    root.join("keep-awake").symlink_metadata().is_ok()
}

fn toggle_awake(s: &mut State) {
    let choice = s.profile.join("keep-awake");
    let Some(w) = &mut s.navigation.welcome else {
        return;
    };
    let saved = if w.awake {
        fs::remove_file(&choice)
    } else {
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&choice)
            .map(drop)
    };
    // Another window may have made the same change first. Show what is saved.
    let wanted = !w.awake;
    w.awake = awake(&s.profile);
    s.notice = (saved.is_err() && w.awake != wanted).then_some(CHOICE);
}

fn toggle_login(s: &mut State) {
    let Some(w) = &mut s.navigation.welcome else {
        return;
    };
    if w.login == Some(AtLogin::Blocked) {
        s.notice = None;
        return login::open_settings();
    }
    let on = w.login != Some(AtLogin::On);
    login::set(on);
    w.login = login::status();
    let saved = matches!(
        (on, w.login),
        (true, Some(AtLogin::On | AtLogin::Blocked)) | (false, Some(AtLogin::Off))
    );
    s.notice = (!saved).then_some(CHOICE);
}

/// What macOS runs at login: every workspace the person did not stop, without a window.
/// The network is often not up yet, and a shared workspace needs it, so keep trying a while.
pub fn start_all(root: &Path) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(600);
    let mut boxes = Vec::new();
    let done = start_with(
        root,
        |path| failure::start(path, "resume"),
        || {
            std::thread::sleep(Duration::from_secs(10));
            Instant::now() < end
        },
        // Each in a process of its own, so one that waits for an answer holds up no other.
        |path, failure| boxes.extend(failure::spawn_box(path, &failure, "login".as_ref())),
    );
    // macOS ends what a login item leaves behind.
    for mut shown in boxes {
        let _ = shown.wait();
    }
    done
}

/// As the old app did at login, a start that failed is told. A server that is not there is
/// tried again first.
fn start_with(
    root: &Path,
    mut start: impl FnMut(&Path) -> std::result::Result<(), Option<StartFailure>>,
    mut again: impl FnMut() -> bool,
    mut tell: impl FnMut(&Path, StartFailure),
) -> Result<()> {
    let mut left: Vec<_> = list(root).into_iter().map(|w| (w.path, None)).collect();
    let mut failed = false;
    loop {
        left.retain_mut(|(path, silent)| match start(path) {
            Ok(()) => false,
            Err(Some(failure)) if !matches!(failure, StartFailure::RemoteSilent(_)) => {
                failed = true;
                tell(path, failure);
                false
            }
            Err(failure) => {
                *silent = failure;
                true
            }
        });
        if left.is_empty() {
            return if failed { Err(OPEN) } else { Ok(()) };
        }
        if !again() {
            for (path, silent) in left {
                if let Some(failure) = silent {
                    tell(&path, failure);
                }
            }
            return Err(OPEN);
        }
    }
}

pub struct Welcome {
    list: Vec<Workspace>,
    current: Option<PathBuf>,
    refresh: Instant,
    awake: bool,
    login: Option<AtLogin>,
    step: Step,
    updates: Option<mpsc::Receiver<Result<Update>>>,
    /// The splash's sentence while a workspace opens.
    splash: &'static str,
    pub wake: Waker,
}
impl Welcome {
    pub fn new(root: &Path) -> Self {
        Self {
            list: list(root),
            current: None,
            refresh: Instant::now() + Duration::from_secs(2),
            awake: awake(root),
            login: login::status(),
            step: Step::Choose,
            updates: None,
            splash: splash::STARTING,
            wake: std::sync::Arc::new(|| {}),
        }
    }
    fn worker(&mut self, job: impl FnOnce(&dyn Fn(Update)) -> Result<Update> + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.updates = Some(rx);
        let wake = self.wake.clone();
        thread::spawn(move || {
            let result = job(&|event| {
                let _ = tx.send(Ok(event));
                wake()
            });
            let _ = tx.send(result);
            wake();
        });
    }
}

/// Where another workspace is chosen: your own page, or before anyone is signed in.
fn on_home(s: &State) -> bool {
    !s.signed_in()
        || ((s.navigation.is_home() && s.you.on_list() || s.on_your_page())
            && !s.find.active
            && !s.conversation.open)
}

fn can_switch(s: &State) -> bool {
    on_home(s)
        && !s.pending
        && s.deliveries.is_empty()
        && !s.huddle.active()
        && !s.composer.recording()
        && (s.status.is_err() || (!s.composer.unsaved() && !s.conversation.open))
}

pub fn header(s: &State, title: El) -> El {
    if s.navigation.finder.is_none() || !on_home(s) {
        return title;
    }
    let enabled = can_switch(s);
    rune::row().gap(16.).child(title).child(
        button("workspaces", "Workspaces")
            .focusable(enabled)
            .off(!enabled)
            .on_press(choose),
    )
}

fn choose(s: &mut State, tx: &mut Tx) {
    let Some((root, _)) = &s.navigation.finder else {
        return;
    };
    if !can_switch(s) {
        return;
    }
    let mut w = Welcome::new(root);
    let focus = w
        .list
        .iter()
        .position(|row| row.path == s.profile)
        .map(|i| format!("workspace-{i}"))
        .unwrap_or_else(|| "create".into());
    w.current = Some(s.profile.clone());
    if let Some(wake) = &s.reader.wake {
        w.wake = wake.clone();
    }
    let mut next = crate::initial(root.clone());
    next.navigation.welcome = Some(w);
    *s = next;
    failure::watch(&s.profile);
    crate::menus::switch_folder(&s.profile);
    tx.clear_text_selection();
    tx.focus(focus, false);
}

fn reserve(root: &Path, prefix: &str) -> Result<PathBuf> {
    let root = crate::workspaces::root_path(root).ok_or(OPEN)?;
    if let Ok(meta) = root.symlink_metadata()
        && !meta.is_dir()
    {
        return Err(OPEN);
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)
        .map_err(|_| OPEN)?;
    if !root.symlink_metadata().is_ok_and(|m| m.is_dir()) {
        return Err(OPEN);
    }
    for i in 1.. {
        let path = if i == 1 {
            root.join(prefix)
        } else {
            root.join(format!("{prefix}{i}"))
        };
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            _ => return Err(OPEN),
        }
    }
    unreachable!()
}

fn save_shared_with(
    root: &Path,
    account: Account,
    save: impl FnOnce(&Path, &hyperidle_profile::Identity, &str) -> std::io::Result<()>,
) -> Result<PathBuf> {
    let identity = hyperidle_profile::Identity {
        address: account.address,
        person: account.person,
        team: account.team,
    };
    let mut matches = discover(root).into_iter().filter(|(_, path)| {
        hyperidle_profile::joined_identity(path)
            .ok()
            .flatten()
            .as_ref()
            == Some(&identity)
    });
    if let Some((_, path)) = matches.next() {
        if matches.next().is_some() {
            return Err("Multiple workspaces match this account. Open one from Workspaces.");
        }
        save(&path, &identity, &account.key).map_err(
            |_| "Couldn’t renew sign-in. Stop this workspace and check Keychain access.",
        )?;
        return Ok(path);
    }
    let path = reserve(root, "Shared")?;
    if save(&path, &identity, &account.key).is_err() {
        let _ = fs::remove_dir_all(&path);
        return Err("The keychain is unavailable, so your key cannot be kept.");
    }
    Ok(path)
}

pub(crate) fn save_last(root: &Path, id: &str) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let (tmp, mut file) = loop {
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = root.join(format!(".last-{pid}-{seq}"));
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
        {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = file
        .write_all(id.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&tmp, root.join("last-workspace")));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

enum Choice {
    Create,
    Existing(PathBuf),
    Shared(Account),
}
pub fn resume(s: &mut State) {
    let last = s.profile.join("last-workspace");
    if !last
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == 36)
    {
        return;
    }
    let Ok(id) = fs::read_to_string(last) else {
        return;
    };
    let Some(w) = &s.navigation.welcome else {
        return;
    };
    let mut matches = w
        .list
        .iter()
        .filter(|row| crate::local::marker(&row.path).as_ref() == Some(&id));
    if let Some(row) = matches.next()
        && matches.next().is_none()
        && !row.signed_out
    {
        open(s, Choice::Existing(row.path.clone()));
    }
}

fn launcher(op: &str, path: &Path) -> bool {
    std::env::current_exe()
        .and_then(|exe| {
            Command::new(exe.with_file_name("hyperidle"))
                .arg(op)
                .arg(path)
                .status()
        })
        .is_ok_and(|status| status.success())
}

const STOP: &str = "Couldn’t stop this workspace. Try again.";
const SIGN_OUT: &str = "Sign-out unconfirmed. Check your connection and Keychain.";

#[cfg(test)]
fn stop_with(root: &Path, path: &Path, run_stop: impl FnOnce(&Path) -> bool) -> Result<()> {
    stop_and_then(root, path, run_stop, |_| Ok(()))
}

fn stop_and_then(
    root: &Path,
    path: &Path,
    run_stop: impl FnOnce(&Path) -> bool,
    after: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    if !discover(root).iter().any(|(_, p)| p == path) {
        return Err(STOP);
    }
    let _window = WindowLock::acquire(path)?;
    let id = crate::local::marker(path).ok_or(STOP)?;
    if !run_stop(path) {
        return Err(STOP);
    }
    let last = root.join("last-workspace");
    if last
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == 36)
        && fs::read_to_string(&last).as_deref().ok() == Some(&id)
        && let Err(e) = fs::remove_file(last)
        && e.kind() != ErrorKind::NotFound
    {
        return Err("Stopped, but could not clear the startup workspace.");
    }
    after(path)
}

fn revoke_key(server: &str, key: &str) -> bool {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .is_ok_and(|rt| {
            rt.block_on(hyperidle_connect::sign_out(server, crate::version(), key))
                .is_ok()
        })
}

fn save_shared_and_revoke(
    root: &Path,
    a: Account,
    save: impl FnOnce(&Path, &hyperidle_profile::Identity, &str) -> std::io::Result<Option<String>>,
    mut revoke: impl FnMut(&str, &str) -> bool,
) -> Result<PathBuf> {
    let server = a.address.clone();
    let key = a.key.clone();
    let result = save_shared_with(root, a, |path, identity, new| {
        if let Some(old) = save(path, identity, new)? {
            revoke(&server, &old);
        }
        Ok(())
    });
    if result.is_err() {
        revoke(&server, &key);
    }
    result
}

fn save_shared(root: &Path, a: Account) -> Result<PathBuf> {
    save_shared_and_revoke(root, a, hyperidle_profile::save, revoke_key)
}

fn stop(s: &mut State, path: PathBuf, sign_out: Option<(String, hyperidle_profile::Identity)>) {
    let Some(w) = &mut s.navigation.welcome else {
        return;
    };
    if !matches!(w.step, Step::Choose)
        || !w.list.iter().any(|row| {
            row.path == path
                && if sign_out.is_some() {
                    !row.signed_out && row.joined == sign_out
                } else {
                    row.running
                }
        })
    {
        return;
    }
    let root = s.profile.clone();
    w.step = if sign_out.is_some() {
        Step::SigningOut
    } else {
        Step::Stopping
    };
    s.notice = None;
    w.worker(move |_| {
        let check = sign_out.clone();
        stop_and_then(
            &root,
            &path,
            move |p| {
                if let Some((id, who)) = &check
                    && (crate::local::marker(p).as_ref() != Some(id)
                        || hyperidle_profile::joined_identity(p)
                            .ok()
                            .flatten()
                            .as_ref()
                            != Some(who))
                {
                    return false;
                }
                launcher("stop", p)
            },
            move |p| {
                if let Some((id, who)) = sign_out {
                    hyperidle_profile::sign_out(p, &id, &who, |key| revoke_key(&who.address, key))
                        .map_err(|_| SIGN_OUT)?;
                }
                Ok(())
            },
        )?;
        Ok(Update::Stopped(path))
    });
}

fn open(s: &mut State, choice: Choice) {
    let Some(w) = s.navigation.welcome.as_mut() else {
        return;
    };
    let allowed = match &choice {
        Choice::Create | Choice::Existing(_) => matches!(w.step, Step::Choose),
        Choice::Shared(_) => matches!(w.step, Step::SigningIn(_)),
    };
    if !allowed {
        return;
    }
    let root = s.profile.clone();
    s.notice = None;
    w.step = Step::Opening;
    w.splash = match &choice {
        Choice::Create => splash::STARTING,
        Choice::Existing(path) => splash::waiting(path),
        Choice::Shared(_) => splash::CONNECTING,
    };
    w.worker(move |_| {
        let (path, created_local) = match choice {
            Choice::Create => (reserve(&root, "Local")?, true),
            Choice::Existing(path) => {
                if !discover(&root).iter().any(|(_, p)| p == &path) {
                    return Err(OPEN);
                }
                if crate::local::raise(&path) {
                    return Ok(Update::Elsewhere);
                }
                (path, false)
            }
            Choice::Shared(a) => (save_shared(&root, a)?, false),
        };
        if let Err(failure) = failure::start(&path, "start") {
            if created_local {
                let _ = fs::remove_dir(&path);
            }
            return match failure {
                Some(failure) => Ok(Update::Failed(path, failure)),
                None => Err(OPEN),
            };
        }
        let lock = WindowLock::acquire(&path)?;
        lock.listen();
        let id = crate::local::marker(&path).ok_or(OPEN)?;
        if save_last(&root, &id).is_err() {
            return Err("Couldn’t remember this workspace. Check storage and try again.");
        }
        Ok(Update::Opened(path, lock))
    });
}

async fn join(address: &str, notify: &dyn Fn(Update)) -> std::result::Result<Account, Error> {
    let login = Login::start(address, crate::version(), |url| {
        Command::new("/usr/bin/open")
            .arg(url.as_str())
            .status()
            .is_ok_and(|s| s.success())
            .then_some(())
            .ok_or(Error::Unavailable)
    })
    .await?;
    let mut company = None;
    loop {
        match login.join(company.as_deref()).await {
            Err(Error::Company) => {
                let (tx, rx) = oneshot::channel();
                notify(Update::Company(tx));
                company = Some(rx.await.map_err(|_| Error::Denied)?);
            }
            result => return result,
        }
    }
}

fn submit(s: &mut State, for_company: bool) {
    let Some(w) = s.navigation.welcome.as_mut() else {
        return;
    };
    match &w.step {
        Step::Address if !for_company && s.name.preedit().is_none() => {
            s.notice = None;
            let Ok(address) = hyperidle_connect::address(&s.name.text) else {
                s.notice = Some(ADDRESS);
                return;
            };
            s.company = Default::default();
            let (cancel, rx) = oneshot::channel();
            w.step = Step::SigningIn(cancel);
            w.worker(move |notify| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| JOIN)?;
                let result = runtime.block_on(async {
                    tokio::select! {
                        _ = rx => Err(Error::Denied),
                        result = join(&address, notify) => result,
                    }
                });
                result.map(Update::Joined).map_err(|e| match e {
                    Error::Unavailable | Error::Revoked | Error::Company | Error::Identity => JOIN,
                    // Some sentences name the address or quote the server; a failed
                    // attempt is rare enough to keep its few bytes.
                    e => e.to_string().leak(),
                })
            })
        }
        Step::Company(..) if for_company && s.company.preedit().is_none() => {
            s.notice = None;
            let name = s.company.text.trim();
            if !(1..=80).contains(&name.encode_utf16().count()) {
                s.notice = Some("Enter a company name up to 80 characters.");
                return;
            }
            if let Step::Company(cancel, send) = std::mem::replace(&mut w.step, Step::Address) {
                w.step = Step::SigningIn(cancel);
                let _ = send.send(name.into());
            }
        }
        _ => {}
    }
}

fn back(s: &mut State) {
    if let Some(w) = &mut s.navigation.welcome {
        w.step = Step::Choose;
        w.updates = None;
        w.list = list(&s.profile);
        w.refresh = Instant::now() + Duration::from_secs(2);
        s.notice = None;
        s.name = Default::default();
        s.company = Default::default();
    }
}
fn leave_form(s: &mut State) {
    if s.navigation
        .welcome
        .as_ref()
        .is_some_and(|w| matches!(w.step, Step::Address | Step::Company(..)))
    {
        back(s);
    }
}
fn cancel_sign_in(s: &mut State) {
    if s.navigation
        .welcome
        .as_ref()
        .is_some_and(|w| matches!(w.step, Step::SigningIn(_)))
    {
        back(s);
    }
}
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    loop {
        let next = {
            let Some(w) = s.navigation.welcome.as_ref() else {
                break;
            };
            let Some(rx) = &w.updates else {
                break;
            };
            rx.try_recv()
        };
        match next {
            Err(mpsc::TryRecvError::Empty) => break,
            Ok(Ok(Update::Company(send))) => {
                if let Some(w) = s.navigation.welcome.as_mut()
                    && matches!(w.step, Step::SigningIn(_))
                    && let Step::SigningIn(cancel) = std::mem::replace(&mut w.step, Step::Address)
                {
                    w.step = Step::Company(cancel, send);
                    tx.focus("company", false);
                    changed = true;
                }
            }
            Ok(Ok(Update::Joined(account))) => {
                if s.navigation
                    .welcome
                    .as_ref()
                    .is_some_and(|w| matches!(w.step, Step::SigningIn(_)))
                {
                    open(s, Choice::Shared(account));
                    changed = true;
                }
            }
            Ok(Ok(Update::Opened(profile, lock))) => {
                if let Some(w) = s.navigation.welcome.as_ref()
                    && matches!(w.step, Step::Opening)
                {
                    let wake = w.wake.clone();
                    let root = s.profile.clone();
                    failure::watch(&profile);
                    *s = crate::initial(profile);
                    s.navigation.finder = Some((root, lock));
                    crate::menus::switch_folder(&s.profile);
                    tx.clear_text_selection();
                    crate::connect(s, wake);
                    if !tx.window_visible() {
                        s.visibility(false);
                    }
                    return true;
                }
            }
            // The old app showed its message and left, whatever was pressed but Retry.
            Ok(Ok(Update::Failed(path, failure))) => {
                if failure::spawn_box(&path, &failure, s.profile.as_os_str()).is_some() {
                    tx.quit();
                } else {
                    back(s);
                    s.notice = Some(OPEN);
                }
                changed = true;
            }
            Ok(Ok(Update::Elsewhere)) => {
                back(s);
                changed = true;
            }
            Ok(Ok(Update::Stopped(path))) => {
                if let Some(w) = &mut s.navigation.welcome
                    && w.current.as_ref() == Some(&path)
                {
                    w.current = None;
                }
                back(s);
                changed = true;
            }
            other => {
                let signing_out = s
                    .navigation
                    .welcome
                    .as_ref()
                    .is_some_and(|w| matches!(w.step, Step::SigningOut));
                let stopping = s
                    .navigation
                    .welcome
                    .as_ref()
                    .is_some_and(|w| matches!(w.step, Step::Stopping));
                let opening = s
                    .navigation
                    .welcome
                    .as_ref()
                    .is_some_and(|w| matches!(w.step, Step::Opening));
                let error = match other {
                    Ok(Err(e)) => e,
                    _ if opening => OPEN,
                    _ if signing_out => SIGN_OUT,
                    _ if stopping => STOP,
                    _ => JOIN,
                };
                if opening || stopping || signing_out {
                    back(s);
                } else if let Some(w) = s.navigation.welcome.as_mut() {
                    w.step = Step::Address;
                    w.updates = None;
                    tx.focus("address", false);
                }
                s.notice = Some(error);
                changed = true;
            }
        }
    }
    if let Some(w) = &mut s.navigation.welcome
        && matches!(w.step, Step::Choose)
        && tx.window_visible()
    {
        let now = Instant::now();
        if now >= w.refresh {
            let rows = list(&s.profile);
            let awake = awake(&s.profile);
            let login = login::status();
            changed |= rows != w.list || awake != w.awake || login != w.login;
            w.awake = awake;
            w.login = login;
            w.list = rows;
            w.refresh = now + Duration::from_secs(2);
        }
        tx.wake_after(w.refresh - now);
    }
    changed
}

pub fn view(s: &State, w: &Welcome, cx: &mut Cx<State>) -> El {
    if matches!(w.step, Step::Opening) {
        return splash::view(cx, w.splash);
    }
    let muted = theme().ink_2;
    let ink = theme().ink;
    let mut page = col()
        .w_full()
        .h_full()
        .padding(36.)
        .gap(14.)
        .fill(theme().canvas)
        .window_drag()
        .child(text("HyperIdle").font(TextStyle::new(32., 650.)).color(ink));
    let title = |label: &'static str| text(label).font(TextStyle::new(18., 550.)).color(ink);
    match &w.step {
        Step::Choose => {
            if !w.list.is_empty() {
                page = page.child(title("Open a workspace"));
                let mut list = col()
                    .w_full()
                    .gap(6.)
                    .grow(1.)
                    .scroll(ScrollSpec::default())
                    .no_window_drag();
                for (i, entry) in w.list.iter().enumerate() {
                    let path = entry.path.clone();
                    let current = if w.current.as_ref() == Some(&path) {
                        "Current · "
                    } else {
                        ""
                    };
                    let status = if entry.signed_out {
                        "Signed out · Sign in"
                    } else if entry.running {
                        "Running"
                    } else {
                        "Stopped"
                    };
                    let label = format!("{current}{status} · {}", entry.name);
                    let address = entry
                        .joined
                        .as_ref()
                        .filter(|_| entry.signed_out)
                        .map(|(_, who)| who.address.clone());
                    let mut row = rune::row().w_full().gap(8.).child(
                        button(format!("workspace-{i}"), &label)
                            .grow(1.)
                            .shrink()
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                if let Some(server) = &address {
                                    if let Some(w) = &mut s.navigation.welcome
                                        && matches!(w.step, Step::Choose)
                                    {
                                        w.step = Step::Address;
                                        s.name = rune::TextEdit::new(server.clone());
                                        s.notice = None;
                                        tx.focus("address", false);
                                    }
                                } else {
                                    open(s, Choice::Existing(path.clone()))
                                }
                            }),
                    );
                    if entry.running {
                        let path = entry.path.clone();
                        row = row.child(
                            button(format!("stop-workspace-{i}"), "Stop")
                                .label(format!("Stop {}", entry.name))
                                .on_press(move |s: &mut State| stop(s, path.clone(), None)),
                        );
                    }
                    if let Some(joined) = entry.joined.clone()
                        && !entry.signed_out
                    {
                        let path = entry.path.clone();
                        row = row.child(
                            button(format!("sign-out-{i}"), "Sign out this Mac")
                                .label(format!("Sign out this Mac from {}", entry.name))
                                .on_press(move |s: &mut State| {
                                    stop(s, path.clone(), Some(joined.clone()))
                                }),
                        );
                    }
                    list = list.child(row);
                }
                page = page
                    .child(list)
                    .child(
                        fact_switch(
                            "keep-awake",
                            "Keep this Mac awake while agents work",
                            w.awake,
                        )
                        .on_press(toggle_awake),
                    )
                    .child(meta(
                        "Uses more battery. Closing the lid still puts it to sleep.",
                    ));
                if let Some(login) = w.login {
                    page = page
                        .child(
                            fact_switch("at-login", "Start at login", login == AtLogin::On)
                                .on_press(toggle_login),
                        )
                        .child(meta(if login == AtLogin::Blocked {
                            "Turned off in System Settings. Press to open Login Items."
                        } else {
                            "Agents work in the background. Workspaces you stopped stay stopped."
                        }));
                }
            } else {
                page = page.child(title("How would you like to get started?"))
            }
            page = page
                .child(
                    accent("create", "Create a workspace")
                        .on_press(|s: &mut State| open(s, Choice::Create)),
                )
                .child(text("Start a new workspace on this Mac.").color(muted))
                .child(button("join", "Join a shared workspace").on_press(
                    |s: &mut State, tx: &mut Tx| {
                        if let Some(w) = &mut s.navigation.welcome
                            && matches!(w.step, Step::Choose)
                        {
                            w.step = Step::Address;
                            s.notice = None;
                            tx.focus("address", false);
                        }
                    },
                ))
                .child(
                    text("Use your team’s server address to sign in.")
                        .color(muted)
                        .wrap(),
                );
        }
        Step::Address | Step::Company(..) => {
            let company = matches!(w.step, Step::Company(..));
            page = page
                .child(title(if company {
                    "What’s your company called?"
                } else {
                    "Join a shared workspace"
                }))
                .child(
                    if company {
                        input(&s.company, "company", "Company name")
                            .on_edit(|s: &mut State| &mut s.company)
                    } else {
                        input(
                            &s.name,
                            "address",
                            "Workspace address, e.g. team.example.com",
                        )
                        .on_edit(|s: &mut State| &mut s.name)
                    }
                    .on_submit(move |s: &mut State, _| submit(s, company)),
                )
                .child(
                    accent(
                        "continue",
                        if company {
                            "Join workspace"
                        } else {
                            "Continue in browser"
                        },
                    )
                    .on_press(move |s: &mut State| submit(s, company)),
                )
                .child(button("back", "Back").on_press(leave_form));
        }
        Step::SigningIn(_) => {
            page = page
                .child(title("Complete sign-in in your browser."))
                .child(button("cancel", "Cancel").on_press(cancel_sign_in))
        }
        Step::Stopping => page = page.child(title("Stopping workspace…")),
        Step::SigningOut => page = page.child(title("Signing out…")),
        // The splash above.
        Step::Opening => {}
    }
    page.child(
        text(s.notice.unwrap_or(""))
            .color(theme().diff_out_ink)
            .wrap(),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};
    fn click(rt: &mut Runtime<State>, key: &str) {
        let [x, y, w, h] = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect;
        rt.pointer_down(x + w / 2., y + h / 2.);
        rt.pointer_up(x + w / 2., y + h / 2.);
        rt.frame(1. / 60.);
    }
    #[test]
    fn finder_can_switch_offline_without_resuming_or_reusing_form_data() {
        let root = tempfile::tempdir().unwrap();
        let dir = reserve(root.path(), "Local").unwrap();
        let id = "550e8400-e29b-41d4-a716-446655440000";
        fs::write(dir.join("workspace-id"), id).unwrap();
        fs::write(dir.join("key"), "demo").unwrap();
        save_last(root.path(), id).unwrap();
        let mut state = crate::initial(root.path().to_owned());
        let mut welcome = Welcome::new(root.path());
        let (tx, rx) = mpsc::channel();
        welcome.updates = Some(rx);
        welcome.step = Step::Opening;
        state.navigation.welcome = Some(welcome);
        tx.send(Ok(Update::Opened(
            dir.clone(),
            WindowLock::acquire(&dir).unwrap(),
        )))
        .unwrap();
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.update(|s, tx| {
            assert!(poll(s, tx));
            s.suspend_screens();
            s.status = Err("Offline");
            s.name.text = "old name".into();
        });
        rt.frame(1. / 60.);
        rt.update(|s, _| s.pending = true);
        rt.frame(1. / 60.);
        click(&mut rt, "workspaces");
        assert!(rt.state.navigation.welcome.is_none());
        rt.update(|s, _| s.pending = false);
        rt.frame(1. / 60.);
        click(&mut rt, "workspaces");
        assert!(matches!(
            rt.state.navigation.welcome.as_ref().unwrap().step,
            Step::Choose
        ));
        assert!(rt.state.name.text.is_empty());
        assert!(rt.state.commands.is_none());
        assert_eq!(
            fs::read_to_string(root.path().join("last-workspace")).unwrap(),
            id
        );
        assert!(WindowLock::acquire(&dir).is_ok());
    }
    #[test]
    fn invalid_join_and_cancel_return_to_choices_without_starting_a_workspace() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("support");
        let mut s = crate::initial(root.clone());
        s.navigation.welcome = Some(Welcome::new(&root));
        crate::setup(&mut s, std::sync::Arc::new(|| {}));
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        click(&mut rt, "join");
        rt.paste("ftp://insecure.example");
        rt.frame(1. / 60.);
        click(&mut rt, "continue");
        assert_eq!(rt.state.notice, Some(ADDRESS));
        click(&mut rt, "back");
        click(&mut rt, "join");
        assert!(rt.state.notice.is_none());
        let (cancel, mut rx) = tokio::sync::oneshot::channel();
        rt.update(|s, _| s.navigation.welcome.as_mut().unwrap().step = Step::SigningIn(cancel));
        rt.frame(1. / 60.);
        click(&mut rt, "cancel");
        assert_eq!(
            rx.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed)
        );
        click(&mut rt, "join");
        assert!(rt.state.commands.is_none());
        assert!(!root.exists());
    }
    #[test]
    fn company_is_sent_to_the_same_sign_in_and_failed_login_allows_retry() {
        let home = tempfile::tempdir().unwrap();
        let mut s = crate::initial(home.path().join("support"));
        let mut w = Welcome::new(&s.profile);
        let (updates, rx) = mpsc::channel();
        let (cancel, mut cancelled) = oneshot::channel();
        w.step = Step::SigningIn(cancel);
        w.updates = Some(rx);
        s.navigation.welcome = Some(w);
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        let (company, mut name) = oneshot::channel();
        updates.send(Ok(Update::Company(company))).unwrap();
        rt.update(|s, tx| assert!(poll(s, tx)));
        rt.frame(1. / 60.);
        rt.paste(" Studio ");
        rt.frame(1. / 60.);
        click(&mut rt, "continue");
        assert_eq!(name.try_recv().unwrap(), "Studio");
        assert_eq!(
            cancelled.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        );
        updates.send(Err(JOIN)).unwrap();
        rt.update(|s, tx| assert!(poll(s, tx)));
        rt.frame(1. / 60.);
        assert_eq!(rt.state.notice, Some(JOIN));
        click(&mut rt, "back");
        click(&mut rt, "join");
        assert!(rt.state.notice.is_none());
    }
    #[test]
    fn new_profiles_never_reuse_an_existing_workspace() {
        let root = tempfile::tempdir().unwrap();
        let a = reserve(root.path(), "Local").unwrap();
        let b = reserve(root.path(), "Local").unwrap();
        assert_eq!(a, root.path().join("Local"));
        assert_eq!(b, root.path().join("Local2"));
    }
}

#[test]
fn finder_resumes_only_the_last_known_workspace() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let dir = root.join("Local");
    fs::create_dir(&dir).unwrap();
    let id = "550e8400-e29b-41d4-a716-446655440000";
    fs::write(dir.join("workspace-id"), id).unwrap();
    fs::write(dir.join("key"), "demo").unwrap();
    let launch = || {
        let mut state = crate::initial(root.to_owned());
        state.navigation.welcome = Some(Welcome::new(root));
        crate::setup(&mut state, std::sync::Arc::new(|| {}));
        state.navigation.welcome.unwrap().step
    };
    assert!(matches!(launch(), Step::Choose));
    fs::write(root.join("last-workspace"), id).unwrap();
    assert!(matches!(launch(), Step::Opening));
    fs::write(
        dir.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440001",
    )
    .unwrap();
    assert!(matches!(launch(), Step::Choose));
}

#[test]
fn only_running_profiles_have_a_stop_action() {
    use rune::{Env, Runtime};
    let root = tempfile::tempdir().unwrap();
    let dir = reserve(root.path(), "Local").unwrap();
    fs::write(
        dir.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440000",
    )
    .unwrap();
    fs::write(dir.join("key"), "demo").unwrap();
    let lock = fs::File::create(dir.join("host.lock")).unwrap();
    let shows_stop = || {
        let mut state = crate::initial(root.path().to_owned());
        state.navigation.welcome = Some(Welcome::new(root.path()));
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        rt.elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("stop-workspace-0"))
    };
    assert!(!shows_stop());
    lock.lock().unwrap();
    assert!(shows_stop());
    drop(lock);
    assert!(!shows_stop());
}

#[test]
fn keep_awake_is_off_until_chosen_and_applies_to_every_workspace() {
    use rune::{Env, Runtime};
    let root = tempfile::tempdir().unwrap();
    let choice = root.path().join("keep-awake");
    let open = || {
        let mut state = crate::initial(root.path().to_owned());
        state.navigation.welcome = Some(Welcome::new(root.path()));
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        rt
    };
    let shown = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("keep-awake") && !e.exiting)
            .then(|| rt.state.navigation.welcome.as_ref().unwrap().awake)
    };
    assert_eq!(shown(&open()), None, "nothing to keep running yet");
    let dir = reserve(root.path(), "Local").unwrap();
    fs::write(
        dir.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440000",
    )
    .unwrap();
    fs::write(dir.join("key"), "demo").unwrap();

    let mut rt = open();
    assert_eq!(shown(&rt), Some(false));
    let press = |rt: &mut Runtime<State>| {
        let (x, y) = rt.find("keep-awake").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1. / 60.);
    };
    press(&mut rt);
    assert!(choice.exists());
    assert_eq!(shown(&rt), Some(true));
    assert_eq!(shown(&open()), Some(true), "remembered next time");
    press(&mut rt);
    assert!(!choice.exists());
    assert_eq!(shown(&rt), Some(false));
}

#[test]
fn login_keeps_trying_only_the_workspaces_that_did_not_start() {
    let root = tempfile::tempdir().unwrap();
    let add = |name: &str| {
        let dir = reserve(root.path(), name).unwrap();
        fs::write(
            dir.join("workspace-id"),
            "550e8400-e29b-41d4-a716-446655440000",
        )
        .unwrap();
        fs::write(dir.join("key"), "demo").unwrap();
        dir
    };
    let (broken, offline, works) = (add("Broken"), add("Offline"), add("Works"));
    let mut tried = vec![];
    let mut waits = 0;
    let mut told = vec![];
    let silent = StartFailure::RemoteSilent("nothing".into());
    let result = start_with(
        root.path(),
        |path| {
            tried.push(path.to_owned());
            if path == works || path == offline && tried.len() > 3 {
                Ok(())
            } else if path == offline {
                Err(Some(silent.clone()))
            } else {
                Err(None)
            }
        },
        || {
            waits += 1;
            waits < 3
        },
        |path, failure| told.push((path.to_owned(), failure)),
    );
    assert!(result.is_err());
    assert_eq!(
        tried,
        [&broken, &offline, &works, &broken, &offline, &broken].map(Clone::clone)
    );
    assert_eq!(told, []);

    // What waiting does not help is told at once; a silent server only when trying ends.
    let mut told = vec![];
    let mut rounds = 0;
    let result = start_with(
        root.path(),
        |path| {
            if path == broken {
                Err(Some(StartFailure::Locked))
            } else if path == offline {
                Err(Some(silent.clone()))
            } else {
                Ok(())
            }
        },
        || {
            rounds += 1;
            rounds < 3
        },
        |path, failure| told.push((path.to_owned(), failure)),
    );
    assert!(result.is_err());
    assert_eq!(told, [(broken, StartFailure::Locked), (offline, silent)]);
}

#[test]
fn login_switch_shows_what_macos_allows() {
    use rune::{Env, Runtime};
    let root = tempfile::tempdir().unwrap();
    let dir = reserve(root.path(), "Local").unwrap();
    fs::write(
        dir.join("workspace-id"),
        "550e8400-e29b-41d4-a716-446655440000",
    )
    .unwrap();
    fs::write(dir.join("key"), "demo").unwrap();
    for (login, checked) in [
        (None, None),
        (Some(AtLogin::Off), Some(false)),
        (Some(AtLogin::On), Some(true)),
        (Some(AtLogin::Blocked), Some(false)),
    ] {
        let mut state = crate::initial(root.path().to_owned());
        let mut welcome = Welcome::new(root.path());
        welcome.login = login;
        state.navigation.welcome = Some(welcome);
        let mut rt = Runtime::new(state, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        let elements = rt.elements();
        let shown = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("at-login"));
        let on = shown.map(|row| {
            let track = elements
                .iter()
                .find(|e| e.rect[2..] == [26., 15.] && e.rect[1] >= row.rect[1])
                .unwrap();
            track.fill == crate::design::Theme::light().ink_2
        });
        assert_eq!(on, checked, "{login:?}");
        assert_eq!(
            elements.iter().any(|e| e
                .text
                .as_deref()
                .is_some_and(|t| t.starts_with("Turned off in System Settings"))),
            login == Some(AtLogin::Blocked)
        );
    }
}
