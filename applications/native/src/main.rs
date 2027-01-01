#![forbid(unsafe_code)]
mod api;
mod app;
mod comments;
mod composer;
mod conversation {
    pub mod new;
}
mod design;
mod draft;
#[cfg(target_os = "macos")]
mod failure;
mod field;
mod find;
#[cfg(target_os = "macos")]
mod huddle;
mod inline_page;
mod knowledge;
mod live;
mod load;
mod local;
mod menus;
mod navigation;
#[cfg(target_os = "macos")]
mod onboarding;
#[cfg(test)]
mod page_words_tests;
mod pane;
mod people;
mod percent;
mod plugins;
mod reader;
mod review;
mod route;
mod send;
mod shown;
mod sidebar;
mod sidebar_data;
mod sidebar_lists;
mod spelling;
mod start;
#[cfg(all(test, target_os = "macos"))]
mod start_tests;
mod timeline;
mod transport;
mod window_state;
mod work;
mod workflows;
mod workspaces;

use crate::design::controls::button;
use app::{Command, Status};
use design::splash;
#[cfg(target_os = "macos")]
use hyperidle_domain::startup::StartFailure;
use rune::{AppSpec, Cx, El, TextEdit, Titlebar, Tx, col, text};
#[cfg(target_os = "macos")]
use std::path::Path;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Instant,
};

/// The app's version: the workspace's, in Cargo.toml.
pub(crate) fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// The workspace's state, what to say of it, whether a setup finished, and the conversation a
/// first start made.
type Update = (Status, Option<&'static str>, bool, Option<String>);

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
    first: start::Start,
    #[cfg(target_os = "macos")]
    join: onboarding::Join,
    commands: Option<Sender<Command>>,
    reader: reader::Reader,
    find: find::Find,
    composer: composer::Composer,
    deliveries: Vec<composer::Delivery>,
    updates: Option<Receiver<Update>>,
    live: Option<live::Live>,
    /// The signed-in person's sidebar.
    sidebar: Option<sidebar::Sidebar>,
    wake: Option<rune::Waker>,
    /// The call, whatever screen is open.
    #[cfg(target_os = "macos")]
    huddle: huddle::Huddle,
    /// The app beside the page, while the address names one.
    pane: Option<pane::Pane>,
    /// The moment to show ages from, when not the Mac's own.
    moment: Option<i64>,
}

impl State {
    /// Seen again, the window makes sure it still shows the right person's workspace.
    fn visibility(&mut self, visible: bool) {
        if visible {
            self.look_at_runner();
            self.check_workspace();
        }
    }

    fn check_workspace(&self) {
        if let Some(commands) = &self.commands {
            let _ = commands.send(Command::Check);
        }
    }

    fn signed_in(&self) -> bool {
        self.status.as_ref().is_ok_and(|s| !s.user.is_empty())
    }
}

fn setup(state: &mut State, wake: rune::Waker) {
    local::wake_with(wake.clone());
    #[cfg(target_os = "macos")]
    if let Some(welcome) = &mut state.navigation.welcome {
        welcome.wake = wake.clone();
        state.wake = Some(wake);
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
    state.wake = Some(wake.clone());
    state.commands = Some(commands);
    state.updates = Some(updates);
    let wake_live = wake.clone();
    state.live = Some(live::Live::start(move || wake_live()));
    thread::spawn(move || app::run(profile, rx, tx, move || wake()));
}

fn poll(state: &mut State, _: f64, tx: &mut Tx) -> bool {
    if local::asked() {
        tx.unhide_app();
        tx.focus_window("main");
    }
    if let Some(left) = window_state::keeper(|k| k.tick(Instant::now())) {
        tx.wake_after(left);
    }
    #[cfg(target_os = "macos")]
    hyperidle_menu::tidy_menu_bar();
    let mut changed = spelling::tick(tx);
    #[cfg(target_os = "macos")]
    {
        changed |= onboarding::poll_join(state, tx);
        if state.navigation.welcome.is_some() {
            return onboarding::poll(state, tx) | changed;
        }
    }
    changed |= field::tick(state, tx) | state.navigation.knowledge.spelled();
    while let Some((status, notice, finished, first)) = state
        .updates
        .as_ref()
        .and_then(|updates| updates.try_recv().ok())
    {
        // A dropped connection leaves the screen as it was.
        let status = match status {
            Err(message) if state.signed_in() && app::keeps_screen(message) => state.status.clone(),
            status => status,
        };
        if notice == Some(app::LOST) {
            state.lost = true;
            changed = true;
        }
        let next_notice = if state.pending && !finished {
            state.notice
        } else {
            notice
        };
        // What a press of Start talking was answered, kept until the next press.
        if finished && notice.is_some() {
            state.first.problem = notice;
            changed = true;
        }
        if !finished && first.is_none() && state.status == status && state.notice == next_notice {
            continue;
        }
        #[cfg(target_os = "macos")]
        if let Err(message) = status
            && state.status != status
            && !splash::is_waiting(message)
        {
            failure::window_error(message);
        }
        // Only another person, or nobody, takes what is open away.
        if state.status != status && !app::same_person(&state.status, &status) {
            state.suspend_reader();
            state.suspend_screens();
            state.navigation.places = Default::default();
            state.suspend_composer();
            state.deliveries.clear();
            state.sidebar = None;
            state.pane = None;
            tx.clear_text_selection();
        }
        state.status = status;
        state.adopt_history();
        state.sync_sidebar();
        // Start.tsx: `navigate(/conversations/<id>?first=1, { replace: true })`.
        if let Some(id) = first {
            let route = route::Page::Conversation {
                id,
                review: None,
                first: true,
            };
            state.replace_with(route.into(), tx);
        }
        state.notice = next_notice;
        state.pending &= !finished;
        changed = true;
    }
    changed |= state.poll_live();
    #[cfg(target_os = "macos")]
    {
        changed |= state.poll_huddle(tx);
    }
    if state
        .status
        .as_ref()
        .is_ok_and(|session| !session.user.is_empty())
    {
        changed |= state.poll_find(tx);
        if state.navigation.is_home() {
            changed |= state.poll_reader(tx);
            changed |= state.poll_review();
        } else {
            changed |= state.poll_screen(tx);
        }
    }
    changed |= state.poll_delivery(tx);
    changed |= state.poll_start(tx);
    changed |= state.poll_person_writes(tx);
    changed |= state.poll_dialog_writes(tx);
    changed |= state.poll_plugin_writes(tx);
    changed |= state.poll_workflow_writes(tx);
    changed |= state.poll_speech(tx);
    state.reconcile_composer();
    changed |= state.poll_sidebar(tx);
    changed |= state.follow_newest(tx);
    changed |= state.poll_pane();
    changed |= state.poll_cursors(tx);
    state.show_live();
    changed
}

fn view(state: &State, cx: &mut Cx<State>) -> El {
    // No Copy or link menu on text either: see `design::controls::FieldBinding`.
    screen(state, cx).selection_menu(
        |_: &State, _, _| rune::PopupMenu::new(),
        |_: &mut State, _, _, _| {},
    )
}

fn screen(state: &State, cx: &mut Cx<State>) -> El {
    spelling::begin_frame();
    let theme = design::apply(
        state.look,
        cx.system_dark(),
        cx.system_reduced_transparency(),
    );
    design::controls::defaults(cx, theme);
    // As Chromium: what leaves the page takes the keyboard with it, to nowhere.
    cx.no_focus_rescue();
    cx.zoom(menus::factor() as f32);
    #[cfg(target_os = "macos")]
    if state.join.shown {
        return onboarding::join_view(state);
    }
    #[cfg(target_os = "macos")]
    if let Some(w) = &state.navigation.welcome {
        return onboarding::view(state, w, cx);
    }
    if let Err(status) = state.status
        && splash::is_waiting(status)
    {
        return splash::view(cx, status);
    }
    // App.tsx `Shell`: nothing is drawn until your own row, or a refusal, arrives.
    if state.awaiting_you() {
        return col().w_full().h_full().fill(theme.canvas);
    }
    let lost = state.lost.then(|| {
        rune::row()
            .gap(theme.sp_2)
            .items_center()
            .child(
                text(app::LOST)
                    .font(theme.t_body)
                    .color(theme.ink)
                    .wrap()
                    .shrink()
                    .min_w(0.),
            )
            .child(button("lost-dismiss", "Dismiss").on_press(|s: &mut State| s.lost = false))
    });
    let screen = match &state.status {
        Err(message) => {
            let parts = std::iter::once(design::first::lead(message)).chain(lost);
            #[cfg(target_os = "macos")]
            let parts = parts.chain(onboarding::switcher(state));
            design::first::page(parts).no_window_drag().child(
                rune::el()
                    .pin(Some(0.), Some(0.), Some(0.), None)
                    .h(window_state::DRAG_TOP)
                    .window_drag(),
            )
        }
        Ok(session) if !session.user.is_empty() => {
            let page = col()
                .w_full()
                .h_full()
                .min_h(0.)
                .fill(theme.canvas)
                .children(lost.map(|row| row.padding(theme.sp_4)));
            if !state.navigation.is_home() {
                navigation::view(state, cx, page)
            } else if state.navigation.review.is_some() {
                review::view(state, cx, page)
            } else {
                reader::view(state, page)
            }
        }
        Ok(_) => start::view(state),
    };
    let screen = if state.sidebar.is_some() && state.signed_in() {
        frame(state, screen, theme, cx)
    } else {
        screen
    };
    // One part of a review may lie over the whole window.
    let screen = match review::wide(state, cx) {
        Some(wide) if state.signed_in() => col()
            .w_full()
            .h_full()
            .child(screen.hidden(true))
            .child(wide),
        _ => screen,
    };
    // ReviewPart.tsx also hears Escape when a field or overlay handles it.
    #[cfg(target_os = "macos")]
    let screen = screen.chain_on_key_preview(|s: &mut State, event, _| {
        if event.key == rune::Key::Escape {
            s.use_pages();
        }
        false
    });
    // Find lies over the whole window, and a dialog over Find, as the old app stacks them.
    let find = (state.signed_in() && state.find.active).then(|| find::view(state));
    let dialog = state
        .signed_in()
        .then(|| people::dialogs::view(state))
        .flatten();
    let screen = screen.children(find).children(dialog);
    // The old window walks its history on the mouse's side buttons, and on nothing else.
    screen
        .on_window_focus(|s: &mut State, focused, tx| {
            s.navigation.knowledge.away = !focused;
            if focused {
                s.look_at_runner();
            } else {
                knowledge::window_blur(s, tx);
            }
        })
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
}

/// app.css `.frame` and `.frame--app`: the sidebar, the open screen beside it, and the app the
/// address names beside that. A window too narrow for the three scrolls sideways.
fn frame(state: &State, screen: El, theme: design::Theme, cx: &Cx<State>) -> El {
    let width = cx.window_size().0;
    let Some(sidebar) = &state.sidebar else {
        return screen;
    };
    let screen = state.bare().unwrap_or(screen);
    let pane = pane::view(state);
    // CSS gives the two panes at least 320 and 360 px. With no pane, only the
    // header can stick out. Keep the page narrow and let the whole frame scroll.
    let beside = pane.is_some();
    let room = (width - theme.w_queue).max(0.);
    let least = if beside { 320. } else { room };
    let extra = if beside {
        0.
    } else {
        // Measure from the page, since both rects move when the frame scrolls.
        cx.layout("document-actions")
            .or_else(|| cx.layout("head-end"))
            .zip(cx.layout("screen"))
            .map_or(0., |(end, screen)| {
                (end[0] + end[2] - screen[0] - room).max(0.)
            })
    };
    let narrow = if beside {
        room < 320. + 360.
    } else {
        extra > 0.
    };
    let column = |el: El, least: f32| {
        let el = el.min_w(least).min_h(0.).h_full();
        if narrow {
            el.w(least)
        } else {
            el.grow(1.).shrink()
        }
    };
    let frame = rune::row()
        .key("frame")
        .w_full()
        .h_full()
        .fill(theme.canvas)
        .child(sidebar::view(state, sidebar))
        .child(column(
            col().key("screen").child(screen),
            if narrow || beside { least } else { 0. },
        ))
        .children(pane.map(|pane| column(pane, 360.)))
        // Rune measures horizontal overflow on direct children only.
        .children((extra > 0.).then(|| rune::el().w(extra)));
    if narrow { frame.scroll_x() } else { frame }
}

fn initial(profile: PathBuf) -> State {
    State {
        navigation: Default::default(),
        look: design::Look::load(&profile),
        status: Err(splash::waiting(&profile)),
        profile,
        notice: None,
        lost: false,
        pending: false,
        name: TextEdit::default(),
        company: TextEdit::default(),
        first: Default::default(),
        #[cfg(target_os = "macos")]
        join: Default::default(),
        commands: None,
        find: Default::default(),
        reader: reader::Reader::default(),
        composer: composer::Composer::default(),
        deliveries: Vec::new(),
        updates: None,
        live: None,
        sidebar: None,
        wake: None,
        #[cfg(target_os = "macos")]
        huddle: Default::default(),
        pane: None,
        moment: sidebar::moment(),
    }
}

fn parse_launch(
    args: &[std::ffi::OsString],
) -> Result<(&str, &std::ffi::OsStr, &[std::ffi::OsString]), &'static str> {
    match args {
        [flag, profile] => Ok((flag.to_str().ok_or(local::PROFILE)?, profile, &[])),
        #[cfg(debug_assertions)]
        [flag, profile, rune @ ..] if flag == "--profile" => Ok(("--profile", profile, rune)),
        #[cfg(debug_assertions)]
        [flag, profile, rune @ ..] if flag == "--welcome" => Ok(("--welcome", profile, rune)),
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
    // A box and nothing else, from a process of its own.
    #[cfg(target_os = "macos")]
    match args.as_slice() {
        [flag, profile, line, then] if flag == "--failed" => {
            if let Some(failure) = line.to_str().and_then(StartFailure::read) {
                failure::failed(Path::new(profile), failure, then);
            }
            return Ok(());
        }
        [flag, logs] if flag == "--crashed" => {
            failure::crashed(Path::new(logs));
            return Ok(());
        }
        _ => {}
    }
    // In debug builds, extra flags after `--profile` go to Rune (e.g. `--snap` for pictures.sh).
    let (flag, profile, rune) = parse_launch(&args)?;
    // Not for pictures and other runs that drive the window.
    #[cfg(target_os = "macos")]
    if rune.is_empty() {
        failure::catch_crashes();
        failure::watch(Path::new(profile));
    }
    let mut state = initial(PathBuf::from(profile));
    let _window = match flag {
        #[cfg(target_os = "macos")]
        "--login" => return onboarding::start_all(&state.profile),
        "--profile" => {
            if local::raise(&state.profile) {
                return Ok(());
            }
            let lock = local::WindowLock::acquire(&state.profile)?;
            lock.listen();
            Some(lock)
        }
        #[cfg(target_os = "macos")]
        "--welcome" => {
            let Some(root) = workspaces::root_path(&state.profile) else {
                return Err(local::PROFILE);
            };
            state.profile = root;
            state.navigation.welcome = Some(onboarding::Welcome::new(&state.profile));
            None
        }
        _ => return Err(local::PROFILE),
    };
    rune::set_labels(menus::name);
    // One window is remembered per folder it was opened for: the Mac's own through the
    // workspaces screen, as the old app's one window was.
    let saved = window_state::keeper(|k| {
        *k = window_state::Keeper::new(&state.profile);
        k.open()
    });
    #[cfg(target_os = "macos")]
    hyperidle_viewer::set_page_zoom(menus::factor());
    let app = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        fonts: design::FONTS,
        families: (design::FONT_UI, design::FONT_MONO),
        ..AppSpec::without_init("HyperIdle", (saved.width as f32, saved.height as f32), view)
    }
    .with_state(state)
    .font_smoothing(design::SMOOTHING)
    .on_visibility(|s: &mut State, visible, _| s.visibility(visible))
    .on_power(power)
    .on_key_capture(sidebar::keys)
    .on_ime(field::ime)
    // main.ts: titleBarStyle "hiddenInset".
    .titlebar(Titlebar::new(window_state::DRAG_TOP).traffic_lights(12., 11.))
    .on_placement(|_: &mut State, placement, tx| {
        // The first placement follows the first frame, which the menu bar is made with.
        #[cfg(target_os = "macos")]
        hyperidle_menu::tidy_menu_bar();
        let now = Instant::now();
        let (fix, wake) = window_state::keeper(|k| {
            let fix = k.correct(placement);
            // A window still on its way to its saved place is not saved.
            let wake = if fix == Default::default() {
                k.placed(placement.into(), now)
            } else {
                None
            };
            (fix, wake)
        });
        if let Some(frame) = fix.frame {
            tx.instant();
            tx.set_window_frame(frame);
        }
        if fix.maximize {
            tx.toggle_maximized();
        }
        if fix.full_screen {
            tx.set_full_screen(true);
        }
        if let Some(left) = wake {
            tx.wake_after(left);
        }
        false
    })
    .on_close(|_s: &mut State, _| {
        _s.close_knowledge();
        // Closing the window ended the old app's call.
        #[cfg(target_os = "macos")]
        {
            // A quit ends the process: the server is told first.
            if _s.huddle.active()
                && let Some(live) = &_s.live
            {
                live.goodbye();
            }
            _s.end_huddle();
        }
        window_state::keeper(|k| k.close())
    })
    .args(rune.iter().map(|arg| arg.to_string_lossy().into_owned()));
    #[cfg(target_os = "macos")]
    let app = app.on_frame_drawn(pane::frost);
    let app = menus::items()
        .into_iter()
        .fold(app, |app, item| app.menu_item(item));
    match (saved.x, saved.y) {
        (Some(x), Some(y)) => app.logical_position((x, y)),
        _ => app,
    }
    .run();
    Ok(())
}

fn power(s: &mut State, event: rune::PowerEvent, _: &mut Tx) {
    #[cfg(target_os = "macos")]
    if s.navigation.welcome.is_some() {
        return;
    }
    use rune::PowerEvent::*;
    match event {
        // What is open stays; the message being written is saved in case the Mac is not woken.
        WillSleep | ScreenLocked | SessionInactive => {
            s.save_edit();
            s.composer.stop_recording();
        }
        DidWake { user: true } | ScreenUnlocked | SessionActive => {
            if let Some(live) = &s.live {
                live.order(live::Order::Reconnect);
            }
            // The window can still count as hidden at this moment.
            s.check_workspace()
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
        assert!(parse_launch(&[os("--welcome"), os("/tmp/p"), os("--snap")]).is_ok());
        assert!(parse_launch(&[os("--profile")]).is_err());
        assert!(parse_launch(&[]).is_err());
    }
}

#[cfg(test)]
mod composer_tests;

#[cfg(all(test, target_os = "macos"))]
mod joined_tests;
