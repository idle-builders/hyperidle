#![cfg(target_os = "macos")]
//! Against a small server of our own and bundles signed ad hoc. A requirement by identifier
//! stands in for the one a release's certificate gives. Nothing here reaches the network.
use hyperidle_domain::sha::{Sha512, hex};
use hyperidle_menu::update::{self, Updater, check_on, interval, released};
use serde_json::Value;
use std::{
    cell::RefCell,
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

const FEED: &str = "native-mac.json";

const ID: &str = "test.hyperidle.app";

#[derive(Clone)]
enum Answer {
    Body(Vec<u8>),
    /// Says nothing and keeps the line open.
    Silent,
    Forbidden,
    /// Promises more than it sends.
    Cut(Vec<u8>),
}

struct Server {
    at: String,
    routes: Arc<Mutex<Vec<(String, Answer)>>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(Mutex::new(Vec::<(String, Answer)>::new()));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let (served, noted) = (routes.clone(), asked.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (served, noted) = (served.clone(), noted.clone());
                thread::spawn(move || {
                    let mut lines = BufReader::new(&stream).lines();
                    let first = lines.next().unwrap().unwrap();
                    let path = first.split(' ').nth(1).unwrap().to_owned();
                    for line in lines {
                        if line.unwrap().is_empty() {
                            break;
                        }
                    }
                    noted.lock().unwrap().push(path.clone());
                    let answer = served
                        .lock()
                        .unwrap()
                        .iter()
                        .find(|(route, _)| *route == path)
                        .map(|(_, answer)| answer.clone());
                    let mut out = &stream;
                    let head = |length| {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
                        )
                    };
                    match answer {
                        Some(Answer::Body(body)) => {
                            let _ = out.write_all(head(body.len()).as_bytes());
                            let _ = out.write_all(&body);
                        }
                        Some(Answer::Cut(body)) => {
                            let _ = out.write_all(head(body.len() + 1000).as_bytes());
                            let _ = out.write_all(&body);
                        }
                        Some(Answer::Silent) => {
                            // Until the other side gives up.
                            let _ = (&stream).read(&mut [0; 1]);
                        }
                        Some(Answer::Forbidden) => {
                            let _ = out.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                        None => {
                            let _ = out.write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            );
                        }
                    }
                });
            }
        });
        Self { at, routes, asked }
    }

    fn set(&self, path: &str, answer: Answer) {
        let mut routes = self.routes.lock().unwrap();
        routes.retain(|(route, _)| route != path);
        routes.push((path.into(), answer));
    }

    fn took(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }

    /// A release in GitHub's shape, with its update file and ZIP.
    fn release(&self, tag: &str, zip: &[u8]) -> Value {
        let version = tag.trim_start_matches('v');
        let name = format!("HyperIdle-{version}-arm64.zip");
        let sum = hex(Sha512::digest(zip));
        let feed = serde_json::json!({
            "version": version, "zipName": name, "size": zip.len(), "sha512": sum,
        });
        self.set(
            &format!("/{tag}/{FEED}"),
            Answer::Body(feed.to_string().into_bytes()),
        );
        self.set(&format!("/{tag}/{name}"), Answer::Body(zip.to_vec()));
        serde_json::json!({
            "tag_name": tag, "draft": false, "prerelease": version.contains('-'),
            "assets": [
                {"name": FEED, "browser_download_url": format!("{}/{tag}/{FEED}", self.at)},
                {"name": name, "browser_download_url": format!("{}/{tag}/{name}", self.at)},
            ],
        })
    }

    fn latest(&self, release: &Value) {
        self.set(
            "/releases/latest",
            Answer::Body(release.to_string().into_bytes()),
        );
    }

    fn all(&self, releases: &[&Value]) {
        let body = serde_json::json!(releases).to_string();
        self.set("/releases?per_page=100", Answer::Body(body.into_bytes()));
    }
}

fn sh(program: &str, args: &[&str]) {
    let status = Command::new(program)
        .args(args)
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "{program} {args:?}");
}

fn path(of: &Path) -> &str {
    of.to_str().unwrap()
}

fn sign(app: &Path, id: &str) {
    let rule = format!("-r=designated => identifier \"{id}\"");
    sh(
        "/usr/bin/codesign",
        &["-f", "-s", "-", "-i", id, &rule, path(app)],
    );
}

/// A bundle of `version`, not signed yet.
fn unsigned(folder: &Path, id: &str, version: &str) -> PathBuf {
    let app = folder.join("Test.app");
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    fs::copy("/usr/bin/true", app.join("Contents/MacOS/test")).unwrap();
    let plist = format!(
        "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict>\
         <key>CFBundleExecutable</key><string>test</string>\
         <key>CFBundleIdentifier</key><string>{id}</string>\
         <key>CFBundleShortVersionString</key><string>{version}</string>\
         </dict></plist>"
    );
    fs::write(app.join("Contents/Info.plist"), plist).unwrap();
    app
}

fn bundle(folder: &Path, version: &str) -> PathBuf {
    let app = unsigned(folder, ID, version);
    sign(&app, ID);
    app
}

fn zipped(app: &Path) -> Vec<u8> {
    let zip = app.with_extension("zip");
    sh(
        "/usr/bin/ditto",
        &["-c", "-k", "--keepParent", path(app), path(&zip)],
    );
    fs::read(zip).unwrap()
}

fn zip_of(version: &str) -> Vec<u8> {
    zipped(&bundle(
        hyperidle_domain::temp::TempDir::new().unwrap().path(),
        version,
    ))
}

fn version_of(app: &Path) -> String {
    let plist = fs::read_to_string(app.join("Contents/Info.plist")).unwrap();
    let after = plist
        .split("CFBundleShortVersionString</key><string>")
        .nth(1);
    after.unwrap().split('<').next().unwrap().to_owned()
}

struct World {
    temp: hyperidle_domain::temp::TempDir,
    app: PathBuf,
    server: Server,
    said: RefCell<Vec<String>>,
}

impl World {
    fn new(version: &str) -> Self {
        let temp = hyperidle_domain::temp::TempDir::new().unwrap();
        fs::create_dir(temp.path().join("Applications")).unwrap();
        let app = bundle(&temp.path().join("Applications"), version);
        Self {
            temp,
            app,
            server: Server::start(),
            said: RefCell::default(),
        }
    }

    fn support(&self) -> PathBuf {
        self.temp.path().join("support")
    }

    fn with(&self, act: impl FnOnce(&Updater)) {
        let log = |line: &str| self.said.borrow_mut().push(line.into());
        let mut updater = Updater::new(&self.support(), &self.app, &log).unwrap();
        updater.releases = self.server.at.clone();
        updater.stall = 1;
        act(&updater);
    }

    fn round(&self) {
        self.with(|updater| updater.round());
    }

    fn install(&self) {
        self.with(|updater| updater.install());
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut *self.said.borrow_mut())
    }

    fn failed(&self) -> bool {
        self.said()
            .iter()
            .any(|line| line.starts_with("[desktop] auto-update failed: "))
    }

    fn installed(&self) -> String {
        version_of(&self.app)
    }

    /// Loads `version` as a round would.
    fn load(&self, version: &str) {
        let release = self
            .server
            .release(&format!("v{version}"), &zip_of(version));
        self.server.latest(&release);
        self.round();
        assert!(Updater::waiting(&self.support()), "{:?}", self.said());
        self.said();
    }
}

#[test]
fn the_time_between_rounds_is_safe() {
    let minute = 60_000;
    for (wanted, ms) in [
        (None, 240 * minute),
        (Some(""), 240 * minute),
        (Some("0"), 240 * minute),
        (Some("soon"), 240 * minute),
        (Some("1000"), 3 * minute),
        (Some("-1"), 3 * minute),
        (Some("300000"), 300_000),
        (Some("2147483648"), 240 * minute),
        (Some("Infinity"), 240 * minute),
    ] {
        assert_eq!(interval(wanted), Duration::from_millis(ms), "{wanted:?}");
    }
}

#[test]
fn checks_at_once_and_again_after_each_round() {
    let seen = RefCell::new(Vec::new());
    let every = Duration::from_secs(7);
    let pause = |wait| {
        assert_eq!(wait, every);
        seen.borrow_mut().push("wait");
        seen.borrow().len() < 4
    };
    check_on(every, pause, || seen.borrow_mut().push("round"));
    assert_eq!(*seen.borrow(), ["round", "wait", "round", "wait"]);
}

#[test]
fn only_the_released_app_updates_itself() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    for (name, id, is) in [
        ("release", "com.hyperidle.native", true),
        ("build", "com.hyperidle.native.development", false),
    ] {
        let app = unsigned(&temp.path().join(name), id, "0.1.0");
        assert_eq!(released(&app), is, "{id}");
    }
}

#[test]
fn says_nothing_but_log_lines_when_up_to_date() {
    let world = World::new("1.0.0");
    let same = world.server.release("v1.0.0", b"-");
    world.server.latest(&same);
    world.round();
    assert_eq!(
        world.said(),
        [
            "[desktop] auto-update: checking",
            "[desktop] auto-update: up-to-date (1.0.0)"
        ]
    );
    assert_eq!(
        world.server.took(),
        ["/releases/latest", "/v1.0.0/native-mac.json"]
    );
    assert!(!Updater::waiting(&world.support()));
}

#[test]
fn logs_a_failed_check_and_a_failed_download() {
    let world = World::new("1.0.0");
    world.round();
    assert!(world.failed());

    let newer = world.server.release("v1.1.0", b"-");
    world.server.latest(&newer);
    world
        .server
        .routes
        .lock()
        .unwrap()
        .retain(|(route, _)| !route.ends_with(".zip"));
    world.round();
    let said = world.said();
    assert_eq!(said[1], "[desktop] auto-update: available 1.1.0");
    assert!(
        said[2].starts_with("[desktop] auto-update failed: "),
        "{said:?}"
    );
    assert!(!Updater::waiting(&world.support()));
}

#[test]
fn a_pre_release_looks_at_its_kind_only_when_stable_offers_nothing() {
    for stable in ["1.0.0", "0.9.0", ""] {
        let world = World::new("1.0.0-rc.7");
        if !stable.is_empty() {
            let release = world.server.release(&format!("v{stable}"), b"-");
            world.server.latest(&release);
        }
        let next = world.server.release("v1.0.0-rc.8", b"-");
        world.server.all(&[&next]);
        world.round();
        let asked = world.server.took();
        let looked = asked.iter().any(|path| path == "/releases?per_page=100");
        assert_eq!(looked, stable != "1.0.0", "stable {stable:?}: {asked:?}");
        let offered = if stable == "1.0.0" {
            stable
        } else {
            "1.0.0-rc.8"
        };
        let line = format!("[desktop] auto-update: available {offered}");
        assert!(world.said().contains(&line), "stable {stable:?}");
    }
}

#[test]
fn a_stable_install_checks_only_stable() {
    let world = World::new("1.0.0");
    let next = world.server.release("v1.1.0-rc.1", b"-");
    world.server.all(&[&next]);
    world.round();
    assert_eq!(world.server.took(), ["/releases/latest"]);
}

#[test]
fn takes_the_first_published_release_of_its_kind() {
    let world = World::new("0.1.0-rc.1");
    let releases: Vec<_> = [
        "v0.1.0-rc.20",
        "v0.2.0-beta.1",
        "site-3",
        "v0.1.0-rc.10",
        "v0.2.0-rc.1",
    ]
    .iter()
    .map(|tag| {
        let mut release = world.server.release(tag, b"-");
        release["draft"] = Value::from(*tag == "v0.1.0-rc.20");
        release
    })
    .collect();
    world.server.all(&releases.iter().collect::<Vec<_>>());
    world.round();
    assert!(
        world
            .said()
            .contains(&"[desktop] auto-update: available 0.1.0-rc.10".into())
    );
}

#[test]
fn never_the_same_or_an_older_version() {
    for (installed, offered, newer) in [
        ("0.1.0-rc.9", "0.1.0-rc.10", true),
        ("0.1.0-rc.9", "0.1.0", true),
        ("0.1.0", "0.1.0-rc.9", false),
        ("0.1.0", "0.1.0", false),
        ("0.2.0", "0.1.9", false),
        ("0.1.0", "0.1.0+2", false),
    ] {
        let world = World::new(installed);
        let release = world.server.release(&format!("v{offered}"), b"-");
        world.server.latest(&release);
        world.round();
        let said = world.said();
        let available = format!("[desktop] auto-update: available {offered}");
        assert_eq!(
            said.contains(&available),
            newer,
            "{installed} {offered}: {said:?}"
        );
    }
}

#[test]
fn loads_a_good_update_once_and_keeps_only_one() {
    let world = World::new("1.0.0");
    world.load("1.1.0");
    assert!(
        world
            .server
            .took()
            .iter()
            .any(|path| path.ends_with(".zip"))
    );
    world.round();
    assert!(
        !world
            .server
            .took()
            .iter()
            .any(|path| path.ends_with(".zip"))
    );
    assert_eq!(
        world.said().last().unwrap(),
        "[desktop] auto-update: downloaded 1.1.0, installs on quit"
    );
    world.load("1.2.0");
    let kept: Vec<_> = fs::read_dir(world.support().join(".update"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(kept, ["staged"]);
    assert_eq!(
        world.installed(),
        "1.0.0",
        "nothing is installed before quit"
    );
}

#[test]
fn a_loaded_update_stays_while_a_newer_one_cannot_be_loaded() {
    let world = World::new("1.0.0");
    world.load("1.1.0");
    let release = world.server.release("v1.2.0", b"not a zip");
    world.server.latest(&release);
    world.round();
    assert!(world.failed());
    world.install();
    assert_eq!(world.installed(), "1.1.0");
}

#[test]
fn a_broken_or_half_file_is_thrown_away_and_loaded_anew() {
    let world = World::new("1.0.0");
    let good = zip_of("1.1.0");
    let release = world.server.release("v1.1.0", &good);
    world.server.latest(&release);
    let mut changed = good.clone();
    *changed.last_mut().unwrap() ^= 1;
    let mut long = good.clone();
    long.extend(vec![0; 100_000]);
    for (what, answer) in [
        ("changed", Answer::Body(changed)),
        ("short", Answer::Body(good[1..].to_vec())),
        ("cut off", Answer::Cut(good[..100].to_vec())),
        ("too long", Answer::Body(long)),
        ("never ending", Answer::Silent),
    ] {
        world
            .server
            .set("/v1.1.0/HyperIdle-1.1.0-arm64.zip", answer);
        world.round();
        let reason = match what {
            "changed" => "sha512 checksum mismatch",
            "short" => "Expected ",
            "too long" => "is longer than",
            _ => "curl:",
        };
        let lines = world.said();
        assert!(lines.last().unwrap().contains(reason), "{what}: {lines:?}");
        let kept = fs::read_dir(world.support().join(".update")).unwrap();
        assert_eq!(kept.count(), 0, "{what}");
    }
    world
        .server
        .set("/v1.1.0/HyperIdle-1.1.0-arm64.zip", Answer::Body(good));
    world.round();
    assert!(Updater::waiting(&world.support()), "{:?}", world.said());
}

#[test]
fn only_an_app_signed_like_the_running_one_and_as_promised_is_kept() {
    let world = World::new("1.0.0");
    let build = |act: &dyn Fn(&Path) -> PathBuf| {
        let temp = hyperidle_domain::temp::TempDir::new().unwrap();
        zipped(&act(temp.path()))
    };
    let bad = [
        ("unsigned", build(&|at| unsigned(at, ID, "1.1.0"))),
        (
            "changed after signing",
            build(&|at| {
                let app = bundle(at, "1.1.0");
                fs::write(app.join("Contents/MacOS/test"), "#!/bin/sh\n").unwrap();
                app
            }),
        ),
        (
            "something added",
            build(&|at| {
                let app = bundle(at, "1.1.0");
                fs::write(app.join("Contents/more"), "").unwrap();
                app
            }),
        ),
        (
            "signed by someone else",
            build(&|at| {
                let app = unsigned(at, ID, "1.1.0");
                sign(&app, "test.someone.else");
                app
            }),
        ),
        (
            "another id",
            build(&|at| {
                let app = unsigned(at, "test.other", "1.1.0");
                sign(&app, ID);
                app
            }),
        ),
        ("another version", build(&|at| bundle(at, "1.0.5"))),
    ];
    for (what, zip) in bad {
        let release = world.server.release("v1.1.0", &zip);
        world.server.latest(&release);
        world.round();
        assert!(world.failed(), "{what}");
        assert!(!Updater::waiting(&world.support()), "{what}");
    }
}

fn beside(world: &World) -> PathBuf {
    world.app.parent().unwrap().join(".Test.app.update.a1B2c3")
}

fn nothing_beside(world: &World) -> bool {
    let folder = fs::read_dir(world.app.parent().unwrap()).unwrap();
    folder.into_iter().all(|entry| {
        let name = entry.unwrap().file_name();
        !name.to_string_lossy().starts_with(".Test.app")
    })
}

#[test]
fn installs_the_loaded_update_in_the_apps_place() {
    let world = World::new("1.0.0");
    world.load("1.1.0");
    // A part of an app from an install that was cut short.
    fs::create_dir_all(beside(&world).join("Test.app/Contents")).unwrap();
    fs::create_dir(world.app.with_file_name(".Test.app.update")).unwrap();
    let not_ours = world.app.with_file_name(".Test.app.update-backup");
    fs::create_dir(&not_ours).unwrap();
    world.install();
    fs::remove_dir(&not_ours).unwrap();
    assert_eq!(world.said(), [""; 0]);
    assert_eq!(world.installed(), "1.1.0");
    let rule = format!("-R=identifier \"{ID}\"");
    sh(
        "/usr/bin/codesign",
        &["--verify", "--deep", "--strict", &rule, path(&world.app)],
    );
    assert!(!Updater::waiting(&world.support()));
    assert!(nothing_beside(&world));
}

#[test]
fn an_update_already_installed_leaves_nothing_behind() {
    let world = World::new("1.1.0");
    let staged = world.support().join(".update/staged");
    bundle(&staged, "1.1.0");
    fs::write(staged.join("receipt"), "1.1.0 -").unwrap();
    // The old app, left by a process that ended right after the exchange.
    bundle(&beside(&world).join("Test.app"), "1.0.0");
    let original = fs::metadata(&world.app).unwrap().ino();
    world.install();
    assert_eq!(fs::metadata(&world.app).unwrap().ino(), original);
    assert_eq!(world.installed(), "1.1.0");
    assert!(!staged.exists() && nothing_beside(&world));
}

#[test]
fn leaves_the_old_app_working_when_it_cannot_be_replaced() {
    for what in [
        "read-only folder",
        "changed since it was loaded",
        "moved away",
        "replaced",
        "another installation",
    ] {
        let world = World::new("1.0.0");
        world.load("1.1.0");
        let folder = world.app.parent().unwrap().to_owned();
        let staged = world.support().join(".update/staged/Test.app");
        let log = |line: &str| world.said.borrow_mut().push(line.into());
        let updater = Updater::new(&world.support(), &world.app, &log).unwrap();
        match what {
            "read-only folder" => {
                fs::set_permissions(&folder, fs::Permissions::from_mode(0o500)).unwrap();
            }
            "changed since it was loaded" => fs::write(staged.join("Contents/more"), "").unwrap(),
            "moved away" => fs::rename(&world.app, folder.join("Moved.app")).unwrap(),
            "another installation" => {
                fs::rename(&world.app, folder.join("Moved.app")).unwrap();
                bundle(&folder, "1.0.1");
            }
            _ => {
                let other = unsigned(&world.temp.path().join("other"), "test.other", "1.0.0");
                fs::remove_dir_all(&world.app).unwrap();
                fs::rename(other, &world.app).unwrap();
            }
        }
        updater.install();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(world.failed(), "{what}");
        if what == "another installation" {
            assert_eq!(world.installed(), "1.0.1");
        } else if what != "moved away" {
            assert_eq!(world.installed(), "1.0.0", "{what}");
        }
        assert!(nothing_beside(&world), "{what}");
    }
}

/// Run from inside an app by the test below, until its input closes.
#[test]
fn held() {
    if std::env::var_os("HI_UPDATE_HELD").is_some() {
        println!("here");
        let _ = std::io::stdin().read(&mut [0; 1]);
    }
}

#[test]
fn waits_until_nothing_of_the_app_runs() {
    let world = World::new("1.0.0");
    let program = world.app.join("Contents/MacOS/held");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    sign(&world.app, ID);
    world.load("1.1.0");
    let mut child = Command::new(&program)
        .args(["--exact", "held", "--nocapture"])
        .env("HI_UPDATE_HELD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(said.any(|line| line.unwrap().ends_with("here")));
    let child = RefCell::new(child);
    let waited = RefCell::new(Vec::new());
    let wait = |pid: i32| {
        waited.borrow_mut().push((pid, world.installed()));
        let mut child = child.borrow_mut();
        drop(child.stdin.take());
        update::wait_for_exit(pid);
    };
    let log = |line: &str| world.said.borrow_mut().push(line.into());
    let mut updater = Updater::new(&world.support(), &world.app, &log).unwrap();
    updater.wait = &wait;
    updater.install();
    let mut child = child.into_inner();
    assert_eq!(*waited.borrow(), [(child.id() as i32, "1.0.0".into())]);
    child.wait().unwrap();
    assert_eq!(world.installed(), "1.1.0", "{:?}", world.said());
}

#[test]
fn both_checks_report_the_version_they_found() {
    let world = World::new("0.2.0-rc.9");
    world.server.latest(&world.server.release("v0.1.0", b"-"));
    world
        .server
        .all(&[&world.server.release("v0.2.0-rc.9", b"-")]);
    world.round();
    assert_eq!(
        world.said(),
        [
            "[desktop] auto-update: checking",
            "[desktop] auto-update: up-to-date (0.1.0)",
            "[desktop] auto-update: checking",
            "[desktop] auto-update: up-to-date (0.2.0-rc.9)",
        ]
    );
}

#[test]
fn a_different_build_substituted_after_download_is_not_installed() {
    let world = World::new("1.0.0");
    world.load("1.1.0");
    let staged = world.support().join(".update/staged");
    fs::remove_dir_all(staged.join("Test.app")).unwrap();
    bundle(&staged, "1.2.0");
    world.install();
    assert_eq!(world.installed(), "1.0.0");
    assert!(world.failed());
}

#[test]
fn a_bad_release_answer_never_starts_a_download() {
    let world = World::new("1.0.0");
    for answer in ["<html>", r#"{"tag_name":"v0.5.0","assets":[]}"#] {
        world
            .server
            .set("/releases/latest", Answer::Body(answer.as_bytes().to_vec()));
        world.round();
        assert!(world.failed());
        assert_eq!(world.server.took(), ["/releases/latest"]);
    }
}

#[test]
fn the_release_transport_refuses_plain_http() {
    let world = World::new("1.0.0");
    let log = |line: &str| world.said.borrow_mut().push(line.into());
    let mut updater = Updater::new(&world.support(), &world.app, &log).unwrap();
    updater.releases = world.server.at.replace("127.0.0.1", "localhost");
    updater.round();
    assert!(world.failed());
    assert!(world.server.took().is_empty());
}

#[test]
fn rate_limit_and_missing_release_are_logged() {
    let world = World::new("1.0.0");
    world.round();
    assert!(world.said().last().unwrap().contains("404"));
    world.server.set("/releases/latest", Answer::Forbidden);
    world.round();
    assert!(world.said().last().unwrap().contains("403"));
}

#[test]
fn a_handmade_stage_cannot_skip_signature_verification() {
    let world = World::new("1.0.0");
    let staged = world.support().join(".update/staged");
    let app = unsigned(&staged, ID, "1.1.0");
    sign(&app, "test.someone.else");
    fs::write(staged.join("receipt"), "1.1.0 -").unwrap();
    world.install();
    assert_eq!(world.installed(), "1.0.0");
    assert!(world.failed());
    assert!(!Updater::waiting(&world.support()));
}

#[test]
fn rejects_unbounded_feed_size_before_downloading() {
    let world = World::new("1.0.0");
    let tag = "v1.1.0";
    let name = "HyperIdle-1.1.0-arm64.zip";
    let feed = serde_json::json!({
        "version": "1.1.0",
        "zipName": name,
        "size": 50_000_000_000u64,
        "sha512": "0".repeat(128),
    });
    world.server.set(
        &format!("/{tag}/{FEED}"),
        Answer::Body(feed.to_string().into_bytes()),
    );
    world.server.set(
        &format!("/{tag}/{name}"),
        Answer::Body(b"should-not-fetch".to_vec()),
    );
    world.server.latest(&serde_json::json!({
        "tag_name": tag,
        "draft": false,
        "prerelease": false,
        "assets": [
            {"name": FEED, "browser_download_url": format!("{}/{tag}/{FEED}", world.server.at)},
            {"name": name, "browser_download_url": format!("{}/{tag}/{name}", world.server.at)},
        ],
    }));
    world.round();
    assert!(world.failed());
    let took = world.server.took();
    assert!(
        !took.iter().any(|path| path.ends_with(".zip")),
        "downloaded zip despite absurd feed.size: {took:?}"
    );
}

#[test]
fn stages_install_privately_and_ignores_preplanted_beside_symlink() {
    let world = World::new("1.0.0");
    world.load("1.1.0");
    let victim = world.temp.path().join("victim");
    fs::create_dir(&victim).unwrap();
    // Simulate another local user planting a symlink at the old predictable `.Test.app.update` path
    // during the wait_for_exit window before replace() runs.
    let program = world.app.join("Contents/MacOS/held");
    fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    sign(&world.app, ID);
    let mut child = Command::new(&program)
        .args(["--exact", "held", "--nocapture"])
        .env("HI_UPDATE_HELD", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(said.any(|line| line.unwrap().ends_with("here")));
    let child = RefCell::new(child);
    let link = world.app.with_file_name(".Test.app.update");
    let wait = |pid: i32| {
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        let mut child = child.borrow_mut();
        drop(child.stdin.take());
        update::wait_for_exit(pid);
    };
    let log = |line: &str| world.said.borrow_mut().push(line.into());
    let mut updater = Updater::new(&world.support(), &world.app, &log).unwrap();
    updater.wait = &wait;
    updater.install();
    child.into_inner().wait().unwrap();
    assert_eq!(
        fs::read_dir(&victim).unwrap().count(),
        0,
        "ditto followed pre-planted beside symlink into victim dir!"
    );
    assert_eq!(world.installed(), "1.1.0", "{:?}", world.said());
}
