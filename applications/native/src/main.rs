#![forbid(unsafe_code)]
mod api;
mod app;
mod ask;
mod asks;
mod composer;
mod conversation;
mod decision;
mod defaults;
mod design;
mod discussion;
mod draft;
mod find;
mod history;
mod inbox;
mod inline_page;
mod knowledge;
mod local;
mod messages;
mod navigation;
#[cfg(target_os = "macos")]
mod onboarding;
mod ordering;
mod people;
mod plugins;
mod reader;
mod references;
mod route;
mod routines;
mod seen;
mod send;
mod settings;
mod sharing;
mod sidebar_lists;
mod task;
mod task_api;
mod teams;
mod threads;
mod transport;
mod watching;
mod work;
mod workspaces;
mod you;

use crate::design::controls::{Css, accent, button, input};
use app::{Command, Status};
use rune::{AppSpec, Color, Cx, El, TextEdit, TextStyle, Tx, col, text};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

type Update = (Status, Option<&'static str>, bool);

struct State {
    navigation: navigation::Navigation,
    profile: PathBuf,
    look: design::Look,
    status: Status,
    notice: Option<&'static str>,
    lost: bool,
    pending: bool,
    name: TextEdit,
    company: TextEdit,
    commands: Option<Sender<Command>>,
    reader: reader::Reader,
    find: find::Find,
    conversation: conversation::Panel,
    tasks: task::Panel,
    you: you::Panel,
    composer: composer::Composer,
    messages: messages::Panel,
    delivery: Option<composer::Delivery>,
    updates: Option<Receiver<Update>>,
}

impl State {
    fn visibility(&mut self, visible: bool) {
        if !visible {
            self.navigation.work.cancel_refresh();
            self.navigation.inbox.cancel_refresh();
        }
        if visible && self.navigation.is_home() {
            self.you.refresh_now();
            if !self.you.open {
                self.reader.refresh_now();
            }
        }
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Visible(visible));
        }
    }

    fn ready(&self) -> bool {
        !self.pending
            && self.status.as_ref().is_ok_and(|s| s.user.is_empty())
            && [&self.name, &self.company].iter().all(|field| {
                field.preedit().is_none()
                    && (1..=80).contains(&field.text.trim().encode_utf16().count())
            })
    }

    fn submit(&mut self) {
        if self.ready()
            && let (Ok(session), Some(tx)) = (&self.status, &self.commands)
        {
            self.pending = tx
                .send(Command::Bind((
                    session.clone(),
                    self.name.text.trim().into(),
                    self.company.text.trim().into(),
                )))
                .is_ok();
            if self.pending {
                self.notice = None;
            }
        }
    }
}

fn setup(state: &mut State, wake: rune::Waker) {
    #[cfg(target_os = "macos")]
    if let Some(welcome) = &mut state.navigation.welcome {
        welcome.wake = wake;
        onboarding::resume(state);
        return;
    }
    connect(state, wake);
}

fn connect(state: &mut State, wake: rune::Waker) {
    let (commands, rx) = mpsc::channel();
    let (tx, updates) = mpsc::channel();
    let profile = state.profile.clone();
    #[cfg(target_os = "macos")]
    {
        state.reader.wake = Some(wake.clone())
    }
    state.commands = Some(commands);
    state.updates = Some(updates);
    thread::spawn(move || app::run(profile, rx, tx, move || wake()));
}

fn poll(state: &mut State, _: f64, tx: &mut Tx) -> bool {
    #[cfg(target_os = "macos")]
    if state.navigation.welcome.is_some() {
        return onboarding::poll(state, tx);
    }
    let mut changed = false;
    while let Some((status, notice, finished)) = state
        .updates
        .as_ref()
        .and_then(|updates| updates.try_recv().ok())
    {
        if notice == Some(app::LOST) {
            state.lost = true;
            changed = true;
        }
        let next_notice = if state.pending && !finished {
            state.notice
        } else {
            notice
        };
        if !finished && state.status == status && state.notice == next_notice {
            continue;
        }
        if state.status.is_err()
            && status.as_ref().is_ok_and(|s| s.user.is_empty())
            && state.name.text.is_empty()
        {
            tx.focus("name", false);
        }
        if state.status != status {
            state.suspend_conversation(&status);
            state.suspend_you(&status);
            // A dropped connection keeps open forms for when it returns.
            let same = app::same_person(&state.status, &status);
            let tasks = std::mem::take(&mut state.tasks);
            state.suspend_reader();
            if same {
                state.tasks = tasks;
            }
            if !state.navigation.is_home() {
                tx.clear_text_selection();
            }
            if !same {
                state.suspend_screens();
            }
            state.suspend_composer(&status);
            state.suspend_message_edit(&status);
        }
        let switched = state.status != status;
        state.status = status;
        state.adopt_history();
        if switched {
            state.resume_you();
            state.resume_conversation();
        }
        state.notice = next_notice;
        state.pending &= !finished;
        changed = true;
    }
    if state.navigation.places.resume && state.adopt_history() {
        state.navigation.places.resume = false;
        state.show(None, tx);
        changed = true;
    }
    #[cfg(target_os = "macos")]
    {
        changed |= state.reconcile_message_app();
        changed |= state.poll_huddle();
    }
    if state
        .status
        .as_ref()
        .is_ok_and(|session| !session.user.is_empty())
    {
        if state.navigation.is_home() {
            changed |= state.poll_you(tx);
            changed |= state.poll_conversation(tx);
            changed |= state.poll_thread_controls(tx);
            changed |= state.poll_reader(tx);
        } else {
            changed |= state.poll_screen(tx);
            changed |= state.poll_visible_lists(tx);
        }
    }
    #[cfg(target_os = "macos")]
    {
        changed |= state.reconcile_message_app();
    }
    state.sync_opened_notifications(tx);
    changed |= state.poll_delivery(tx);
    changed |= state.poll_message_edit(tx);
    changed |= state.poll_speech(tx);
    changed |= state.poll_mentions(tx);
    changed |= state.poll_tasks();
    state.reconcile_composer();
    changed
}

fn view(state: &State, cx: &mut Cx<State>) -> El {
    let theme = design::apply(
        state.look,
        cx.system_dark(),
        cx.system_reduced_transparency(),
    );
    design::controls::defaults(cx, theme);
    #[cfg(target_os = "macos")]
    if let Some(w) = &state.navigation.welcome {
        return onboarding::view(state, w);
    }
    let ink = theme.ink;
    let muted = Color::srgb(0x655e53);
    let title = text("HyperIdle").font(TextStyle::new(28., 650.)).color(ink);
    #[cfg(target_os = "macos")]
    let title = onboarding::header(state, title);
    let base = col()
        .w_full()
        .h_full()
        .padding(20.)
        .gap(9.)
        .fill(theme.canvas)
        // The old window walks its history on the mouse's side buttons, and on nothing else.
        .on_button(|s: &mut State, button, tx| match button {
            rune::PointerButton::Back => {
                s.back(tx);
                true
            }
            rune::PointerButton::Forward => {
                s.forward(tx);
                true
            }
            _ => false,
        })
        .child(title);
    let base = if state.lost {
        base.child(
            rune::row()
                .gap(9.)
                .child(text(app::LOST).color(ink).wrap())
                .child(button("lost-dismiss", "Dismiss").on_press(|s: &mut State| s.lost = false)),
        )
    } else {
        base
    };
    match &state.status {
        Err(message) => base.child(text(*message).color(muted).wrap()),
        Ok(session) if !session.user.is_empty() && !state.navigation.is_home() => {
            navigation::view(state, base)
        }
        Ok(session) if !session.user.is_empty() && state.you.open => you::view(state, base),
        Ok(session) if !session.user.is_empty() => reader::view(
            state,
            base.on_key_preview(|s: &mut State, event, tx| {
                let plain =
                    !event.mods.cmd && !event.mods.ctrl && !event.mods.alt && !event.mods.shift;
                if s.conversation.open {
                    if plain
                        && matches!(event.key, rune::Key::Escape)
                        && !s.conversation.preediting()
                    {
                        s.cancel_conversation(tx);
                        return true;
                    }
                    return false;
                }
                if s.reader.controls.open {
                    if plain
                        && matches!(event.key, rune::Key::Escape)
                        && !s.reader.controls.preediting()
                    {
                        s.close_thread_controls(tx);
                        return true;
                    }
                    return false;
                }
                if event.mods.cmd && matches!(event.key, rune::Key::Command('f')) {
                    if s.find.active {
                        tx.focus("find-query", false);
                    } else {
                        s.show_find(tx);
                    }
                    return true;
                }
                if !s.find.active
                    && !s.tasks.is_open()
                    && s.reader.can_compose()
                    && s.messages.is_open()
                    && matches!(event.key, rune::Key::Escape)
                    && !event.mods.cmd
                    && !event.mods.ctrl
                    && !event.mods.alt
                    && !event.mods.shift
                    && !s.messages.preediting()
                {
                    s.cancel_message_edit(tx);
                    return true;
                }
                false
            }),
        ),
        Ok(_) => {
            let enabled = state.ready();
            let label = if state.pending {
                "Setting up…"
            } else {
                "Start workspace"
            };
            base.child(
                text("Set up your workspace")
                    .font(TextStyle::new(18., 550.))
                    .color(ink),
            )
            .child(
                input(&state.name, "name", "Your name")
                    .on_edit(|s: &mut State| &mut s.name)
                    .on_submit(|_: &mut State, tx: &mut Tx| tx.focus("company", false)),
            )
            .child(
                input(&state.company, "company", "Company name")
                    .on_edit(|s: &mut State| &mut s.company)
                    .on_submit(|s: &mut State, _| s.submit()),
            )
            .child(
                accent("start", label)
                    .focusable(enabled)
                    .off(!enabled)
                    .on_press(|s: &mut State| s.submit()),
            )
            .child(text(state.notice.unwrap_or("")).color(muted).wrap())
        }
    }
}

fn initial(profile: PathBuf) -> State {
    State {
        navigation: Default::default(),
        look: design::Look::load(&profile),
        profile,
        status: Err("Connecting to workspace…"),
        notice: None,
        lost: false,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        commands: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: reader::Reader::default(),
        tasks: Default::default(),
        you: Default::default(),
        composer: composer::Composer::default(),
        messages: messages::Panel::default(),
        delivery: None,
        updates: None,
    }
}

fn parse_launch(
    args: &[std::ffi::OsString],
) -> Result<(&str, &std::ffi::OsStr, &[std::ffi::OsString]), &'static str> {
    match args {
        [flag, profile] => Ok((flag.to_str().ok_or(local::PROFILE)?, profile, &[])),
        #[cfg(debug_assertions)]
        [flag, profile, rune @ ..] if flag == "--profile" => Ok(("--profile", profile, rune)),
        _ => Err(local::PROFILE),
    }
}

fn launch() -> Result<(), &'static str> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(debug_assertions)]
    if let [flag, rest @ ..] = args.as_slice()
        && flag == "--gallery"
    {
        design::gallery::run(rest);
        return Ok(());
    }
    // In debug builds, extra flags after `--profile` go to Rune (e.g. `--snap` for pictures.sh).
    let (flag, profile, rune) = parse_launch(&args)?;
    let mut state = initial(PathBuf::from(profile));
    let _window = match flag {
        #[cfg(target_os = "macos")]
        "--login" => return onboarding::start_all(&state.profile),
        "--profile" => Some(local::WindowLock::acquire(&state.profile)?),
        #[cfg(target_os = "macos")]
        "--welcome" => {
            let Some(root) = workspaces::root_path(&state.profile) else {
                return Err(local::PROFILE);
            };
            state.look = design::Look::load(&root);
            state.profile = root;
            state.navigation.welcome = Some(onboarding::Welcome::new(&state.profile));
            None
        }
        _ => return Err(local::PROFILE),
    };
    let scheme = state.look.scheme();
    AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        fonts: design::FONTS,
        families: (design::FONT_UI, design::FONT_MONO),
        ..AppSpec::without_init("HyperIdle", (720., 580.), view)
    }
    .with_state(state)
    .font_smoothing(design::SMOOTHING)
    .color_scheme(scheme)
    .on_visibility(|s: &mut State, visible, _| s.visibility(visible))
    .on_power(power)
    .args(rune.iter().map(|arg| arg.to_string_lossy().into_owned()))
    .run();
    Ok(())
}

fn power(s: &mut State, event: rune::PowerEvent, tx: &mut Tx) {
    #[cfg(target_os = "macos")]
    if s.navigation.welcome.is_some() {
        return;
    }
    use rune::PowerEvent::*;
    match event {
        WillSleep | ScreenLocked | SessionInactive => {
            s.visibility(false);
            s.suspend_conversation(&Err("Reconnecting…"));
            s.suspend_you(&Err("Reconnecting…"));
            s.suspend_reader();
            s.save_kept();
            s.suspend_screens();
            s.navigation.places.resume = true;
            s.suspend_composer(&Err("Reconnecting…"));
            s.suspend_message_edit(&Err("Reconnecting…"));
            tx.clear_text_selection();
            s.status = Err("Reconnecting…");
        }
        DidWake { user: true } | ScreenUnlocked | SessionActive => {
            s.visibility(tx.window_visible())
        }
        _ => {}
    }
}

fn main() {
    if let Err(message) = launch() {
        eprintln!("{message}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn parse_launch_accepts_profile_and_rejects_bad_args() {
        let os = |s: &str| OsString::from(s);
        let plain = [os("--profile"), os("/tmp/p")];
        let (flag, profile, rune) = parse_launch(&plain).unwrap();
        assert_eq!(flag, "--profile");
        assert_eq!(profile, "/tmp/p");
        assert!(rune.is_empty());

        let with_rune = [os("--profile"), os("/tmp/p"), os("--snap"), os("out.png")];
        let (flag, profile, rune) = parse_launch(&with_rune).unwrap();
        assert_eq!(flag, "--profile");
        assert_eq!(profile, "/tmp/p");
        assert_eq!(rune, &[os("--snap"), os("out.png")]);

        assert!(parse_launch(&[os("--login"), os("/tmp/p")]).is_ok());
        assert!(parse_launch(&[os("--welcome"), os("/tmp/p")]).is_ok());
        assert!(parse_launch(&[os("--login"), os("/tmp/p"), os("--snap")]).is_err());
        assert!(parse_launch(&[os("--welcome"), os("/tmp/p"), os("--snap")]).is_err());
        assert!(parse_launch(&[os("--profile")]).is_err());
        assert!(parse_launch(&[]).is_err());
    }
}

#[cfg(test)]
mod reader_tests;

#[cfg(test)]
mod composer_tests;

#[cfg(all(test, target_os = "macos"))]
mod joined_tests;
