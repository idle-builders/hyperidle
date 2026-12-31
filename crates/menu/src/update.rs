//! The app updates itself as the old one did: a released app looks for a newer release, loads it
//! silently, and puts it in its own place once nothing of the app runs.
use crate::{
    Kqueue,
    version::{Version, is_prerelease, kind},
};
use hyperidle_domain::Lock;
use hyperidle_domain::sha::{Sha512, hex};
use serde_json::Value;
use std::{
    ffi::{CString, OsStr},
    fs::{self, DirBuilder, File},
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

/// Set only when the app is built: whoever runs it cannot point it elsewhere.
const RELEASES: &str = match option_env!("HYPERIDLE_UPDATE_URL") {
    Some(url) => url,
    None => "https://api.github.com/repos/idle-builders/hyperidle",
};
/// The file `tools/app-mac/release.sh` puts next to the ZIP.
const FEED: &str = "native-mac.json";
const MAX_ANSWER: u64 = 4 * 1024 * 1024;
const MAX_DOWNLOAD: u64 = 512 * 1024 * 1024;
/// A line that says nothing for this long is dead.
const STALL_SECONDS: u32 = 60;

type Result<T> = std::result::Result<T, String>;

/// The time between two rounds, from `HYPERIDLE_UPDATE_INTERVAL_MS`.
pub fn interval(wanted: Option<&str>) -> Duration {
    const DEFAULT: f64 = 4. * 60. * 60. * 1000.;
    let ms = wanted
        .and_then(|words| words.trim().parse::<f64>().ok())
        .filter(|ms| *ms != 0. && !ms.is_nan())
        .unwrap_or(DEFAULT);
    let ms = if ms > f64::from(i32::MAX) {
        DEFAULT
    } else {
        ms.max(3. * 60. * 1000.)
    };
    Duration::from_millis(ms as u64)
}

/// One round now, and the next one `every` after the last has ended, while `pause` says so.
pub fn check_on(every: Duration, mut pause: impl FnMut(Duration) -> bool, mut round: impl FnMut()) {
    loop {
        round();
        if !pause(every) {
            return;
        }
    }
}

/// True for the released app, whose name and id the release script takes from `common.sh`.
pub fn released(app: &Path) -> bool {
    const SHARED: &str = include_str!("../../../tools/app-mac/common.sh");
    let id = SHARED
        .split_once("\nid=")
        .and_then(|(_, rest)| rest.lines().next());
    id.is_some() && plist(app, "CFBundleIdentifier").ok().as_deref() == id
}

fn run(program: &str, args: &[&OsStr]) -> Result<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{program}: {}", said.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn plist(app: &Path, key: &str) -> Result<String> {
    let file = app.join("Contents/Info.plist");
    let args = ["-extract", key, "raw"].map(OsStr::new);
    let args = [args[0], args[1], args[2], file.as_os_str()];
    Ok(run("/usr/bin/plutil", &args)?.trim().to_owned())
}

fn version_of(app: &Path) -> Result<Version> {
    let words = plist(app, "CFBundleShortVersionString")?;
    Version::parse(&words).map_err(|e| format!("Invalid version {words}: {e}"))
}

/// What a new build must satisfy to be the same app by the same people.
fn requirement_of(app: &Path) -> Result<String> {
    let args = [OsStr::new("-d"), OsStr::new("-r-"), app.as_os_str()];
    run("/usr/bin/codesign", &args)?
        .lines()
        .find_map(|line| line.trim_start_matches("# ").strip_prefix("designated => "))
        .filter(|rule| !rule.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "The app has no designated requirement".into())
}

/// A process whose program lies in the app, apart from this one.
fn running_from(app: &Path) -> Option<i32> {
    let mut pids = vec![0 as libc::pid_t; 512];
    loop {
        let bytes = std::mem::size_of_val(&pids[..]) as libc::c_int;
        // SAFETY: the buffer is writable and its size in bytes is given.
        let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        if count < pids.len() as i32 {
            pids.truncate(count.max(0) as usize);
            break;
        }
        pids.resize(pids.len() * 2, 0);
    }
    let mut path = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let own = std::process::id() as i32;
    pids.into_iter().find(|&pid| {
        // SAFETY: the buffer is writable and its size is given.
        let len = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
        pid != own
            && len > 0
            && Path::new(OsStr::from_bytes(&path[..len as usize])).starts_with(app)
    })
}

/// Sleeps until the process ends.
pub fn wait_for_exit(pid: i32) {
    let Some(kq) = Kqueue::open() else { return };
    if kq.watch_exit(pid) {
        // SAFETY: kevent is plain C data, only written by the call.
        let mut events = [unsafe { std::mem::zeroed::<libc::kevent>() }];
        kq.wait(&mut events, None);
    }
}

fn inode(path: &Path) -> Result<u64> {
    fs::symlink_metadata(path)
        .map(|m| m.ino())
        .map_err(|e| e.to_string())
}

fn writable(path: &Path) -> bool {
    CString::new(path.as_os_str().as_bytes())
        // SAFETY: a valid C string.
        .is_ok_and(|path| unsafe { libc::access(path.as_ptr(), libc::W_OK) } == 0)
}

/// Exchanges two folders in one step, so there is never a moment without a whole app.
fn exchange(one: &Path, other: &Path) -> Result<()> {
    let c = |path: &Path| CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string());
    let (one, other) = (c(one)?, c(other)?);
    // SAFETY: two valid C strings.
    if unsafe { libc::renamex_np(one.as_ptr(), other.as_ptr(), libc::RENAME_SWAP) } != 0 {
        let why = std::io::Error::last_os_error();
        return Err(format!("Could not replace the app: {why}"));
    }
    Ok(())
}

/// CFNetwork resolves the Mac's proxy exceptions for this address.
fn system_proxy(url: &str) -> Option<String> {
    use objc2::{msg_send, rc::Retained, runtime::NSObjectProtocol};
    use objc2_foundation::{NSArray, NSDictionary, NSObject, NSString, NSURL};
    type Proxy = NSDictionary<NSString, NSObject>;
    #[link(name = "CFNetwork", kind = "framework")]
    unsafe extern "C" {
        fn CFNetworkCopySystemProxySettings() -> *mut Proxy;
        fn CFNetworkCopyProxiesForURL(url: &NSURL, settings: &Proxy) -> *mut NSArray<Proxy>;
        static kCFProxyTypeKey: &'static NSString;
        static kCFProxyHostNameKey: &'static NSString;
        static kCFProxyPortNumberKey: &'static NSString;
        static kCFProxyTypeHTTPS: &'static NSString;
        static kCFProxyTypeSOCKS: &'static NSString;
    }
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    // SAFETY: Copy returns owned, toll-free bridged Foundation objects. The keys are CFStrings.
    unsafe {
        let settings = Retained::from_raw(CFNetworkCopySystemProxySettings())?;
        let proxies = Retained::from_raw(CFNetworkCopyProxiesForURL(&url, &settings))?;
        let proxy = proxies.firstObject()?;
        let kind = proxy.objectForKey(kCFProxyTypeKey)?;
        let scheme = if kind.isEqual(Some(kCFProxyTypeHTTPS)) {
            "http"
        } else if kind.isEqual(Some(kCFProxyTypeSOCKS)) {
            "socks5h"
        } else {
            return None;
        };
        let value = |key| -> Option<Retained<NSString>> {
            let object = proxy.objectForKey(key)?;
            Some(msg_send![&*object, description])
        };
        Some(format!(
            "{scheme}://{}:{}",
            value(kCFProxyHostNameKey)?,
            value(kCFProxyPortNumberKey)?
        ))
    }
}

/// Reads an address into `into`, and fails once it is longer than `limit`.
fn fetch(local: bool, url: &str, limit: u64, stall: u32, into: &mut impl Write) -> Result<u64> {
    let stall = stall.to_string();
    let mut command = Command::new("/usr/bin/curl");
    command.arg("-q");
    if local {
        command.args(["--noproxy", "*", "--proto", "=http,https"]);
    } else {
        command.args(["--proto", "=https", "--proto-redir", "=https"]);
        if let Some(proxy) = system_proxy(url) {
            command.arg("--proxy").arg(proxy);
        }
    }
    let mut curl = command
        .args(["-sSfL", "-A", "HyperIdle", "--connect-timeout", "30"])
        .args(["--speed-limit", "1", "--speed-time", &stall, "--", url])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let said = curl.stdout.take().ok_or("No answer")?;
    let kept = std::io::copy(&mut said.take(limit.saturating_add(1)), into)
        .map_err(|e| e.to_string())
        .and_then(|read| {
            if read > limit {
                Err(format!("{url} is longer than {limit} bytes"))
            } else {
                Ok(read)
            }
        });
    if kept.is_err() {
        let _ = curl.kill();
    }
    let out = curl.wait_with_output().map_err(|e| e.to_string())?;
    let read = kept?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{url}: {}", why.trim()));
    }
    Ok(read)
}

/// One release as its update file describes it.
#[derive(Debug)]
struct Release {
    version: Version,
    url: String,
    size: u64,
    sha512: String,
}

fn asset<'a>(release: &'a Value, name: &str) -> Result<&'a str> {
    release["assets"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|asset| asset["name"] == name)
        .and_then(|asset| asset["browser_download_url"].as_str())
        .ok_or_else(|| format!("Cannot find {name} in release {}", release["tag_name"]))
}

fn tagged(release: &Value) -> Option<Version> {
    let tag = release["tag_name"].as_str()?;
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

pub struct Updater<'a> {
    /// The address of the releases, fixed when the app is built. Tests have their own.
    pub releases: String,
    app: PathBuf,
    /// Holds at most one update.
    folder: PathBuf,
    id: String,
    version: Version,
    requirement: String,
    inode: u64,
    /// Seconds of silence after which a download is given up.
    pub stall: u32,
    /// Returns once the process has ended.
    pub wait: &'a dyn Fn(i32),
    log: &'a dyn Fn(&str),
}

impl<'a> Updater<'a> {
    /// The updater of the app at `app`, as it is now.
    pub fn new(support: &Path, app: &Path, log: &'a dyn Fn(&str)) -> Result<Self> {
        Ok(Self {
            releases: RELEASES.into(),
            app: fs::canonicalize(app).map_err(|e| e.to_string())?,
            folder: support.join(".update"),
            id: plist(app, "CFBundleIdentifier")?,
            version: version_of(app)?,
            requirement: requirement_of(app)?,
            inode: inode(app)?,
            stall: STALL_SECONDS,
            wait: &wait_for_exit,
            log,
        })
    }

    pub fn failed(&self, why: &str) {
        (self.log)(&format!("[desktop] auto-update failed: {why}"));
    }

    /// Looks once, and loads what is newer. A pre-release also looks at pre-releases of its kind,
    /// but only when the latest stable release offers nothing.
    pub fn round(&self) {
        let found = self.check(false).or_else(|| {
            let pre = is_prerelease(&self.version);
            pre.then(|| self.check(true)).flatten()
        });
        if let Some(release) = found
            && let Err(why) = self.load(&release)
        {
            self.failed(&why);
        }
    }

    fn check(&self, prerelease: bool) -> Option<Release> {
        (self.log)("[desktop] auto-update: checking");
        let release = match self.latest(prerelease) {
            Ok(release) => release,
            Err(why) => {
                self.failed(&why);
                return None;
            }
        };
        let version = &release.version;
        if version.cmp_precedence(&self.version).is_gt() {
            (self.log)(&format!("[desktop] auto-update: available {version}"));
            Some(release)
        } else {
            (self.log)(&format!("[desktop] auto-update: up-to-date ({version})"));
            None
        }
    }

    fn local(&self) -> bool {
        self.releases.starts_with("http://127.0.0.1:")
    }

    fn answer(&self, url: &str) -> Result<Value> {
        let mut said = Vec::new();
        fetch(self.local(), url, MAX_ANSWER, self.stall, &mut said)?;
        serde_json::from_slice(&said).map_err(|e| format!("{url}: {e}"))
    }

    fn latest(&self, prerelease: bool) -> Result<Release> {
        let path = if prerelease {
            "releases?per_page=100"
        } else {
            "releases/latest"
        };
        let answer = self.answer(&format!("{}/{path}", self.releases))?;
        let release = if prerelease {
            answer
                .as_array()
                .into_iter()
                .flatten()
                .filter(|release| release["draft"] != true)
                .filter_map(|release| Some((tagged(release)?, release)))
                .find(|(version, _)| kind(version) == kind(&self.version))
                .map(|(_, release)| release)
                .ok_or("No published versions on GitHub")?
        } else {
            &answer
        };
        let feed = self.answer(asset(release, FEED)?)?;
        let text = |key: &str| {
            feed[key]
                .as_str()
                .ok_or_else(|| format!("{FEED} has no {key}"))
        };
        Ok(Release {
            version: Version::parse(text("version")?).map_err(|e| e.to_string())?,
            url: asset(release, text("zipName")?)?.to_owned(),
            size: feed["size"]
                .as_u64()
                .filter(|&size| (1..=MAX_DOWNLOAD).contains(&size))
                .ok_or_else(|| format!("{FEED} has an invalid size"))?,
            sha512: text("sha512")?.to_ascii_lowercase(),
        })
    }

    /// The one gate that matters: signed as the running app is, unchanged, and what was promised.
    fn verify(&self, app: &Path, version: &Version) -> Result<()> {
        if !app.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err("The update is not an app".into());
        }
        let requirement = format!("-R={}", self.requirement);
        let args = ["--verify", "--deep", "--strict", &requirement].map(OsStr::new);
        let args = [args[0], args[1], args[2], args[3], app.as_os_str()];
        run("/usr/bin/codesign", &args)?;
        let (id, found) = (plist(app, "CFBundleIdentifier")?, version_of(app)?);
        if id != self.id || found != *version {
            return Err(format!(
                "Expected {} {version}, found {id} {found}",
                self.id
            ));
        }
        Ok(())
    }

    /// The loaded update: the app, and the sum of the ZIP it came from.
    fn staged(&self) -> Option<(PathBuf, Version, String)> {
        let staged = self.folder.join("staged");
        let receipt = fs::read_to_string(staged.join("receipt")).ok()?;
        let (version, sum) = receipt.split_once(' ')?;
        Some((
            only_app(&staged)?,
            Version::parse(version).ok()?,
            sum.into(),
        ))
    }

    fn forget(&self) {
        let _ = fs::remove_dir_all(self.folder.join("staged"));
        self.forget_parts();
    }

    fn forget_parts(&self) {
        let _ = fs::remove_dir_all(self.folder.join("unpacked"));
        let _ = fs::remove_file(self.folder.join("download"));
    }

    fn load(&self, release: &Release) -> Result<()> {
        let loaded = self.staged().is_some_and(|(app, version, sum)| {
            version == release.version
                && sum == release.sha512
                && self.verify(&app, &release.version).is_ok()
        });
        if !loaded {
            // One loaded before stays until the newer one is whole and verified.
            self.forget_parts();
            let done = self.download(release);
            self.forget_parts();
            done?;
        }
        (self.log)(&format!(
            "[desktop] auto-update: downloaded {}, installs on quit",
            release.version
        ));
        Ok(())
    }

    fn download(&self, release: &Release) -> Result<()> {
        make_folder(&self.folder)?;
        let zip = self.folder.join("download");
        let mut file = Summed {
            file: File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&zip)
                .map_err(|e| e.to_string())?,
            sum: Sha512::new(),
        };
        let size = fetch(
            self.local(),
            &release.url,
            release.size,
            self.stall,
            &mut file,
        )?;
        if size != release.size {
            return Err(format!("Expected {} bytes, got {size}", release.size));
        }
        let sum = hex(file.sum.finish());
        if sum != release.sha512 {
            return Err("sha512 checksum mismatch".into());
        }
        let unpacked = self.folder.join("unpacked");
        let args = [OsStr::new("-xk"), zip.as_os_str(), unpacked.as_os_str()];
        run("/usr/bin/ditto", &args)?;
        let app = only_app(&unpacked).ok_or("The update holds no app")?;
        self.verify(&app, &release.version)?;
        let receipt = File::create_new(unpacked.join("receipt")).map_err(|e| e.to_string())?;
        write!(&receipt, "{} {sum}", release.version).map_err(|e| e.to_string())?;
        let _ = fs::remove_dir_all(self.folder.join("staged"));
        fs::rename(&unpacked, self.folder.join("staged")).map_err(|e| e.to_string())
    }

    /// True while an update waits to be installed.
    pub fn waiting(support: &Path) -> bool {
        support.join(".update/staged").is_dir()
    }

    /// Waits until nothing of the app runs, then puts the loaded update in its place. The app is
    /// not started. One process does this at a time.
    pub fn install(&self) {
        let Ok(()) = make_folder(&self.folder) else {
            return;
        };
        let lock = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.folder.join("install.lock"));
        let Ok(lock) = lock else { return };
        let lock = Lock(lock);
        if lock.0.try_lock().is_err() {
            return;
        }
        let (Some(parent), Some(name)) = (self.app.parent(), self.app.file_name()) else {
            return;
        };
        // A part of an app, or the old one, from an earlier install that was cut short.
        let left = format!(".{}.update", name.to_string_lossy());
        for entry in fs::read_dir(parent).into_iter().flatten().flatten() {
            let found = entry.file_name();
            let suffix = found.to_str().and_then(|found| found.strip_prefix(&left));
            // As `TempDir` names it below, or without an ending as before.
            if suffix.is_some_and(|s| s.is_empty() || s.len() == 7 && s.starts_with('.')) {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        while let Some((staged, version, _)) = self.staged() {
            if let Some(pid) = running_from(&self.app) {
                (self.wait)(pid);
                continue;
            }
            let done = self.replace(&staged, parent, name, &version);
            match done {
                Ok(false) => continue,
                Ok(true) => self.forget(),
                Err(why) => self.failed(&why),
            }
            return;
        }
    }

    /// `false` when something of the app started meanwhile.
    fn replace(
        &self,
        staged: &Path,
        parent: &Path,
        name: &OsStr,
        version: &Version,
    ) -> Result<bool> {
        // Moved, renamed or another app in its place: leave it as it is.
        let installed = version_of(&self.app)?;
        if inode(&self.app)? != self.inode
            || installed != self.version
            || plist(&self.app, "CFBundleIdentifier")? != self.id
        {
            return Err(format!("{} is another app", self.app.display()));
        }
        if !version.cmp_precedence(&installed).is_gt() {
            return Ok(true);
        }
        if !self.app.parent().is_some_and(writable) || !writable(&self.app) {
            return Err(format!("{} cannot be written", self.app.display()));
        }
        // Beside the app, so that the exchange stays on one disk, and in a new folder only this
        // user can enter: nobody else can change the copy between its check and the exchange.
        let stage = hyperidle_domain::temp::TempDir::with_prefix(
            parent,
            &format!(".{}.update.", name.to_string_lossy()),
        )
        .map_err(|e| e.to_string())?;
        let beside = stage.path().join(name);
        let args = [staged.as_os_str(), beside.as_os_str()];
        run("/usr/bin/ditto", &args)?;
        let copy = inode(&beside)?;
        if let Err(why) = self.verify(&beside, version) {
            self.forget();
            return Err(why);
        }
        if running_from(&self.app).is_some() {
            return Ok(false);
        }
        if inode(&beside)? != copy || inode(&self.app)? != self.inode {
            return Err("The app moved during installation".into());
        }
        exchange(&beside, &self.app)?;
        Ok(true)
    }
}

struct Summed {
    file: File,
    sum: Sha512,
}

impl Write for Summed {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.file.write_all(bytes)?;
        self.sum.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

fn make_folder(folder: &Path) -> Result<()> {
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(|e| e.to_string())
}

fn only_app(folder: &Path) -> Option<PathBuf> {
    let mut apps = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension() == Some(OsStr::new("app")));
    apps.next().filter(|_| apps.next().is_none())
}
