use crate::{State, field, local::WindowLock, reader::button, workspaces::discover};
use hyperidle_connect::{Account, Error, Login};
use rune::{Color, El, ScrollSpec, TextStyle, Tx, Waker, col, text};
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
};
use tokio::sync::oneshot;

#[cfg(test)]
#[path = "onboarding_review_tests.rs"]
mod review_tests;

const ADDRESS: &str = "Enter an HTTPS workspace address.";
const OPEN: &str = "Couldn’t open this workspace. Check its location and try again.";
const JOIN: &str = "Couldn’t sign in. Check the address and try again.";
type Result<T> = std::result::Result<T, &'static str>;

enum Step {
    Choose,
    Address,
    SigningIn(oneshot::Sender<()>),
    Company(oneshot::Sender<()>, oneshot::Sender<String>),
    Opening,
}
enum Update {
    Company(oneshot::Sender<String>),
    Joined(Account),
    Opened(PathBuf, WindowLock),
}
pub struct Welcome {
    list: Vec<(String, PathBuf)>,
    step: Step,
    updates: Option<mpsc::Receiver<Result<Update>>>,
    pub wake: Waker,
}
impl Welcome {
    pub fn new(root: &Path) -> Self {
        Self {
            list: discover(root),
            step: Step::Choose,
            updates: None,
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
    let path = reserve(root, "Shared")?;
    let identity = hyperidle_profile::Identity {
        address: account.address,
        person: account.person,
        team: account.team,
    };
    if save(&path, &identity, &account.key).is_err() {
        let _ = fs::remove_dir_all(&path);
        return Err("Couldn’t save this sign-in. Check Keychain access and try again.");
    }
    Ok(path)
}

fn save_last(root: &Path, id: &str) -> std::io::Result<()> {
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
        .filter(|(_, path)| crate::local::marker(path).as_ref() == Some(&id));
    if let Some((_, path)) = matches.next()
        && matches.next().is_none()
    {
        open(s, Choice::Existing(path.clone()));
    }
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
    w.worker(move |_| {
        let (path, created_local) = match choice {
            Choice::Create => (reserve(&root, "Local")?, true),
            Choice::Existing(path) => {
                if !discover(&root).iter().any(|(_, p)| p == &path) {
                    return Err(OPEN);
                }
                (path, false)
            }
            Choice::Shared(a) => (save_shared_with(&root, a, hyperidle_profile::save)?, false),
        };
        let launcher = std::env::current_exe()
            .map_err(|_| OPEN)?
            .with_file_name("hyperidle");
        if !Command::new(launcher)
            .arg("start")
            .arg(&path)
            .status()
            .is_ok_and(|s| s.success())
        {
            if created_local {
                let _ = fs::remove_dir(&path);
            }
            return Err(OPEN);
        }
        let lock = WindowLock::acquire(&path)?;
        let id = crate::local::marker(&path).ok_or(OPEN)?;
        if save_last(&root, &id).is_err() {
            return Err("Couldn’t remember this workspace. Check storage and try again.");
        }
        Ok(Update::Opened(path, lock))
    });
}

async fn join(address: &str, notify: &dyn Fn(Update)) -> std::result::Result<Account, Error> {
    let login = Login::start(address, "1.0.0", |url| {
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
                    Error::Busy => "Another sign-in is in progress. Try again shortly.",
                    Error::Timeout => "Sign-in timed out. Try again.",
                    Error::Denied => "Sign-in was declined. Try again.",
                    Error::Version => "This server needs a different version of HyperIdle.",
                    _ => JOIN,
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
        w.list = discover(&s.profile);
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
                    *s = crate::initial(profile);
                    tx.clear_text_selection();
                    crate::connect(s, wake, Some(lock));
                    if !tx.window_visible() {
                        s.visibility(false);
                    }
                    return true;
                }
            }
            other => {
                let opening = s
                    .navigation
                    .welcome
                    .as_ref()
                    .is_some_and(|w| matches!(w.step, Step::Opening));
                let error = match other {
                    Ok(Err(e)) => e,
                    _ if opening => OPEN,
                    _ => JOIN,
                };
                if opening {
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
    changed
}

fn primary(key: &str, label: &str) -> El {
    rune::el()
        .key(key.to_owned())
        .label(label.to_owned())
        .role("button")
        .focusable(true)
        .px(16.)
        .py(13.)
        .radius(8.)
        .fill(Color::srgb(0x17604f))
        .child(
            text(label.to_owned())
                .font(TextStyle::new(16., 550.))
                .color(Color::srgb(0xffffff)),
        )
}
pub fn view(s: &State, w: &Welcome) -> El {
    let muted = Color::srgb(0x655e53);
    let ink = Color::srgb(0x282622);
    let mut page = col()
        .w_full()
        .h_full()
        .padding(36.)
        .gap(14.)
        .fill(Color::srgb(0xf7f5ef))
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
                    .scroll(ScrollSpec::default());
                for (i, (name, path)) in w.list.iter().enumerate() {
                    let path = path.clone();
                    list = list.child(
                        button(format!("workspace-{i}"), name)
                            .fill(Color::srgb(0xffffff))
                            .w_full()
                            .padding(12.)
                            .on_press(move |s: &mut State| open(s, Choice::Existing(path.clone()))),
                    );
                }
                page = page.child(list);
            } else {
                page = page.child(title("How would you like to get started?"))
            }
            page = page
                .child(
                    primary("create", "Create a workspace")
                        .on_press(|s: &mut State| open(s, Choice::Create)),
                )
                .child(text("Start a new workspace on this Mac.").color(muted))
                .child(
                    button("join", "Join a shared workspace")
                        .px(16.)
                        .py(13.)
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            if let Some(w) = &mut s.navigation.welcome
                                && matches!(w.step, Step::Choose)
                            {
                                w.step = Step::Address;
                                s.notice = None;
                                tx.focus("address", false);
                            }
                        }),
                )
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
                        field(&s.company, "company", "Company name")
                            .on_edit(|s: &mut State| &mut s.company)
                    } else {
                        field(
                            &s.name,
                            "address",
                            "Workspace address, e.g. team.example.com",
                        )
                        .on_edit(|s: &mut State| &mut s.name)
                    }
                    .on_submit(move |s: &mut State, _| submit(s, company)),
                )
                .child(
                    primary(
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
        Step::Opening => page = page.child(title("Opening workspace…")),
    }
    page.child(
        text(s.notice.unwrap_or(""))
            .color(Color::srgb(0x9e3d27))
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
    fn invalid_join_and_cancel_return_to_choices_without_starting_a_workspace() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("support");
        let mut s = crate::initial(root.clone());
        s.navigation.welcome = Some(Welcome::new(&root));
        crate::setup(&mut s, std::sync::Arc::new(|| {}));
        let mut rt = Runtime::new(s, crate::view, (720., 580.), Env::new(false, 2.));
        rt.frame(1. / 60.);
        click(&mut rt, "join");
        rt.paste("http://insecure.example");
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
