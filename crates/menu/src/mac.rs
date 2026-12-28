use hyperidle_menu::{
    Icon, Stop, log,
    update::{self, Updater},
};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSBundleImageExtension, NSMenu, NSMenuItem,
    NSRunningApplication, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
};
use objc2_foundation::{NSBundle, NSObject, NSObjectNSThreadPerformAdditions, NSString};
use std::{
    cell::OnceCell,
    fs,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

struct App {
    root: PathBuf,
    app: PathBuf,
    stop: Arc<Stop>,
    shown: OnceCell<(Retained<NSStatusItem>, Retained<NSMenu>)>,
    reply: Arc<Mutex<Option<String>>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = App]
    struct Actions;

    impl Actions {
        #[unsafe(method(open:))]
        fn open(&self, _sender: Option<&AnyObject>) {
            let ivars = self.ivars();
            if ivars.stop.pressed() {
                return;
            }
            // What Finder does: brings an open window forward, or starts the app.
            if let Ok(mut child) = Command::new("/usr/bin/open").arg(&ivars.app).spawn() {
                thread::spawn(move || child.wait());
            }
        }

        #[unsafe(method(stop:))]
        fn stop(&self, _sender: Option<&AnyObject>) {
            let ivars = self.ivars();
            let (stop, root, app) = (ivars.stop.clone(), ivars.root.clone(), ivars.app.clone());
            thread::spawn(move || {
                let launcher = app.join("Contents/MacOS/hyperidle");
                stop.run(
                    &root,
                    Duration::from_secs(10),
                    || close_windows(&app),
                    |profile| {
                        Command::new(&launcher)
                            .arg("stop")
                            .arg(profile)
                            .stdout(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success())
                    },
                );
            });
        }

        /// For tools/app-mac/test.sh, which cannot click without a permission question.
        #[unsafe(method(probe:))]
        fn probe(&self, words: &NSString) {
            let Some((item, menu)) = self.ivars().shown.get() else {
                return;
            };
            match words.to_string().as_str() {
                "open" => menu.performActionForItemAtIndex(1),
                "stop" => menu.performActionForItemAtIndex(3),
                "menu" => {
                    *self.ivars().reply.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some(describe(item, menu, self.mtm()));
                }
                _ => {}
            }
        }
    }
);

fn describe(item: &NSStatusItem, menu: &NSMenu, mtm: MainThreadMarker) -> String {
    let button = item.button(mtm);
    let tip = button.as_ref().and_then(|b| b.toolTip());
    let template = button
        .and_then(|b| b.image())
        .is_some_and(|i| i.isTemplate());
    let mut out = format!(
        "tooltip: {}\ntemplate icon: {template}\n",
        tip.map(|t| t.to_string()).unwrap_or_default()
    );
    for i in 0..menu.numberOfItems() {
        let Some(row) = menu.itemAtIndex(i) else {
            continue;
        };
        out.push_str(&if row.isSeparatorItem() {
            "---\n".into()
        } else {
            let off = if row.isEnabled() { "" } else { " (disabled)" };
            format!("{}{off}\n", row.title())
        });
    }
    out
}

/// Quits every window of this copy of HyperIdle, as ⌘Q does.
fn close_windows(app: &Path) {
    let Some(own) = NSBundle::mainBundle().bundleIdentifier() else {
        return;
    };
    let own = own.to_string();
    let Some(id) = own.strip_suffix(".menu") else {
        return;
    };
    let app = fs::canonicalize(app).ok();
    let windows =
        NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(id));
    for i in 0..windows.count() {
        let window = windows.objectAtIndex(i);
        let at = window
            .bundleURL()
            .and_then(|url| url.path())
            .and_then(|path| fs::canonicalize(path.to_string()).ok());
        if at == app {
            window.terminate();
        }
    }
}

fn entry(
    menu: &NSMenu,
    title: &str,
    action: Option<objc2::runtime::Sel>,
    target: &Actions,
    mtm: MainThreadMarker,
) {
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::new(),
        )
    };
    unsafe { item.setTarget(Some(target)) };
    item.setEnabled(action.is_some());
    menu.addItem(&item);
}

fn show(actions: &Actions, mtm: MainThreadMarker) -> (Retained<NSStatusItem>, Retained<NSMenu>) {
    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm) {
        match NSBundle::mainBundle().imageForResource(&NSString::from_str("TrayIconTemplate")) {
            Some(image) => {
                image.setTemplate(true);
                button.setImage(Some(&image));
            }
            // Without its picture the menu must still be reachable.
            None => button.setTitle(&NSString::from_str("HyperIdle")),
        }
        button.setToolTip(Some(&NSString::from_str("HyperIdle")));
    }
    let menu = NSMenu::new(mtm);
    menu.setAutoenablesItems(false);
    entry(&menu, "HyperIdle is running", None, actions, mtm);
    entry(&menu, "Open HyperIdle", Some(sel!(open:)), actions, mtm);
    menu.addItem(&NSMenuItem::separatorItem(mtm));
    entry(&menu, "Stop HyperIdle", Some(sel!(stop:)), actions, mtm);
    // With a menu, macOS opens it on the first click, so a double-click never arrives.
    item.setMenu(Some(&menu));
    (item, menu)
}

/// Starts the process that installs a loaded update once the app has ended. It outlives this
/// one, however this one ends; a second one leaves at once.
fn start_installer(root: &Path) {
    if !Updater::waiting(root) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let mut installer = Command::new(exe);
    installer
        .arg("--install")
        .arg(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe.
    unsafe {
        installer.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    if let Ok(mut child) = installer.spawn() {
        thread::spawn(move || child.wait());
    }
}

/// Looks for updates beside the menu, for as long as the app runs.
fn keep_up_to_date(root: PathBuf, app: PathBuf) {
    thread::spawn(move || {
        if !update::released(&app) {
            return;
        }
        let say = |line: &str| log(&root, line);
        let updater = match Updater::new(&root, &app, &say) {
            Ok(updater) => updater,
            Err(why) => return say(&format!("[desktop] auto-update failed: {why}")),
        };
        // One loaded before, which a restart or a forced end kept from being installed.
        start_installer(&root);
        let every = std::env::var("HYPERIDLE_UPDATE_INTERVAL_MS").ok();
        let pause = |every| {
            thread::sleep(every);
            true
        };
        update::check_on(update::interval(every.as_deref()), pause, || {
            updater.round();
            start_installer(&root);
        });
    });
}

pub fn run() {
    let mut args = std::env::args_os().skip(1).peekable();
    let install = args.next_if(|arg| arg == "--install").is_some();
    let Some(root) = args.next().map(PathBuf::from) else {
        return;
    };
    // The icon sits in HyperIdle.app/Contents/Helpers/<its own>.app.
    let Some(app) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.ancestors().nth(6).map(Path::to_path_buf))
        .filter(|app| app.join("Contents/MacOS/hyperidle").is_file())
    else {
        return;
    };
    if install {
        let say = |line: &str| log(&root, line);
        match Updater::new(&root, &app, &say) {
            Ok(updater) => updater.install(),
            Err(why) => say(&format!("[desktop] auto-update failed: {why}")),
        }
        return;
    }
    let Some(icon) = Icon::claim_running(&root) else {
        return;
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let ns_app = NSApplication::sharedApplication(mtm);
    ns_app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    let stop = Arc::new(Stop::default());
    let reply = Arc::new(Mutex::new(None));
    let test = std::env::var_os("HYPERIDLE_MENU_TEST").is_some();
    // The bundle smoke test runs the released binary offline.
    if !test || option_env!("HYPERIDLE_UPDATE_URL").is_some() {
        keep_up_to_date(root.clone(), app.clone());
    }
    let actions = Actions::alloc(mtm).set_ivars(App {
        root,
        app,
        stop: stop.clone(),
        shown: OnceCell::new(),
        reply: reply.clone(),
    });
    let actions: Retained<Actions> = unsafe { msg_send![super(actions), init] };
    let _ = actions.ivars().shown.set(show(&actions, mtm));
    // Lives as long as the process, which the watcher ends.
    let target = Retained::as_ptr(&actions) as usize;
    thread::spawn(move || {
        let probe = |words: &str| {
            // SAFETY: `actions` outlives this thread; the main thread runs the AppKit loop
            // and never blocks on this thread.
            unsafe {
                (*(target as *const NSObject)).performSelectorOnMainThread_withObject_waitUntilDone(
                    sel!(probe:),
                    Some(&NSString::from_str(words)),
                    true,
                )
            };
            reply.lock().unwrap_or_else(|e| e.into_inner()).take()
        };
        icon.watch(&stop, test.then_some(probe));
        std::process::exit(0);
    });
    ns_app.run();
}
