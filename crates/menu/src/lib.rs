//! What the menu bar icon decides, apart from AppKit. A workspace runs while its host holds
//! `host.lock`, and the icon lives exactly as long as one does.
#![cfg(target_os = "macos")]
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        Condvar, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use std::os::fd::AsRawFd;

mod app_menu;
pub mod update;
mod version;
pub use app_menu::tidy_menu_bar;

/// Brings another HyperIdle process forward.
pub fn activate(pid: i32) {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid) {
        app.unhide();
        app.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows);
    }
}

objc2::define_class!(
    #[unsafe(super(objc2_foundation::NSObject))]
    #[thread_kind = objc2::MainThreadOnly]
    struct DialogHandler;

    impl DialogHandler {
        #[unsafe(method(handleQuitEvent:withReplyEvent:))]
        fn handle_quit_event(
            &self,
            _event: Option<&objc2::runtime::AnyObject>,
            _reply: Option<&objc2::runtime::AnyObject>,
        ) {
            use objc2::MainThreadOnly;
            let app = objc2_app_kit::NSApplication::sharedApplication(self.mtm());
            app.abortModal();
        }
    }
);

/// Readies a process that only shows a box: in front, and closed by `Stop HyperIdle` and by
/// logging out, which AppKit refuses while a box is open.
pub fn prepare_dialog() {
    use objc2::{
        MainThreadMarker, MainThreadOnly, class, msg_send, rc::Retained, runtime::AnyObject, sel,
    };
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    thread_local! {
        static HANDLER: std::cell::OnceCell<Retained<DialogHandler>> =
            const { std::cell::OnceCell::new() };
    }
    HANDLER.with(|slot| {
        slot.get_or_init(|| {
            // AppKit sets its own handler here, so this one has to come after.
            app.finishLaunching();
            // SAFETY: plain AppKit calls on the main thread; the handler lives as long as it.
            unsafe {
                let handler: Retained<DialogHandler> = msg_send![DialogHandler::alloc(mtm), init];
                let events: *mut AnyObject =
                    msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
                let _: () = msg_send![
                    events,
                    setEventHandler: &*handler,
                    andSelector: sel!(handleQuitEvent:withReplyEvent:),
                    forEventClass: u32::from_be_bytes(*b"aevt"),
                    andEventID: u32::from_be_bytes(*b"quit"),
                ];
                handler
            }
        });
    });
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
}

/// Process id of the peer listening on a connected Unix socket.
pub fn peer_pid(stream: &UnixStream) -> Option<i32> {
    let mut pid: libc::pid_t = 0;
    let mut len = std::mem::size_of::<libc::pid_t>() as libc::socklen_t;
    // SAFETY: valid open socket fd and properly sized out-buffer.
    let rc = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_LOCAL,
            libc::LOCAL_PEERPID,
            (&raw mut pid).cast(),
            &raw mut len,
        )
    };
    (rc == 0 && pid > 0).then_some(pid)
}

/// Brings forward the HyperIdle process listening on a connected socket.
pub fn activate_peer(stream: &UnixStream) {
    if let Some(pid) = peer_pid(stream) {
        activate(pid);
    }
}

/// True when `path` is a plain file whose lock is held, without acquiring any lock on it.
pub fn locked(path: &Path) -> bool {
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    {
        let Ok(file) = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
        else {
            return false;
        };
        if !file.metadata().is_ok_and(|m| m.is_file()) {
            return false;
        }
        let mut fl = libc::flock {
            l_start: 0,
            l_len: 0,
            l_pid: 0,
            l_type: libc::F_RDLCK as _,
            l_whence: libc::SEEK_SET as _,
        };
        // SAFETY: valid fd and initialized flock struct; F_GETLK never acquires a lock.
        let ok = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &raw mut fl) == 0 };
        ok && fl.l_type == libc::F_WRLCK as libc::c_short
    }
}

/// The workspaces in the support folder whose host runs.
pub fn running(root: &Path) -> Vec<PathBuf> {
    let mut found: Vec<_> = std::iter::once(root.to_path_buf())
        .chain(
            fs::read_dir(root)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path()),
        )
        .filter(|profile| locked(&profile.join("host.lock")))
        .collect();
    found.sort();
    found
}

/// The folder of the workspace whose log was written last, a running one first: where lines
/// about the app as a whole go.
fn log_folder(root: &Path) -> Option<PathBuf> {
    std::iter::once(root.to_path_buf())
        .chain(
            fs::read_dir(root)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path()),
        )
        .filter(|profile| profile.join("workspace-id").is_file())
        .max_by_key(|profile| {
            let written = fs::metadata(profile.join("logs/server.log")).and_then(|m| m.modified());
            (locked(&profile.join("host.lock")), written.ok())
        })
        .map(|profile| profile.join("logs"))
}

/// Adds a line about the app as a whole to that log. One short write, so it stays whole beside
/// the workspace's own writer, which rotates the file.
pub fn log(root: &Path, line: &str) {
    let Some(folder) = log_folder(root) else {
        return;
    };
    let _ = fs::create_dir_all(&folder);
    let file = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(folder.join("server.log"));
    if let Ok(mut file) = file {
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

/// A locked file, unlocked when dropped. Closing it is not enough: a program another thread is
/// starting right now still has a copy of it, and the lock with it.
struct Lock(File);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// The one icon of a support folder.
pub struct Icon {
    root: PathBuf,
    lock: Lock,
    socket: UnixListener,
}

fn socket(root: &Path) -> PathBuf {
    root.join("menu-bar.sock")
}

fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

fn same_user(stream: &UnixStream) -> bool {
    let (mut uid, mut gid) = (0 as libc::uid_t, 0 as libc::gid_t);
    // SAFETY: valid open socket fd and initialized out-pointers.
    let ok = unsafe { libc::getpeereid(stream.as_raw_fd(), &raw mut uid, &raw mut gid) == 0 };
    ok && uid == euid()
}

struct Kqueue(libc::c_int);

impl Kqueue {
    fn open() -> Option<Self> {
        // SAFETY: kqueue takes no arguments.
        let fd = unsafe { libc::kqueue() };
        (fd >= 0).then_some(Self(fd))
    }

    fn add(&self, ident: usize, filter: i16, flags: u16, fflags: u32) -> bool {
        let ev = libc::kevent {
            ident,
            filter,
            flags,
            fflags,
            data: 0,
            udata: std::ptr::null_mut(),
        };
        // SAFETY: valid kqueue fd and single kevent.
        unsafe {
            libc::kevent(
                self.0,
                &raw const ev,
                1,
                std::ptr::null_mut(),
                0,
                std::ptr::null(),
            ) >= 0
        }
    }

    fn watch_read(&self, fd: libc::c_int) -> bool {
        self.add(fd as usize, libc::EVFILT_READ, libc::EV_ADD, 0)
    }

    fn watch_exit(&self, pid: i32) -> bool {
        self.add(
            pid as usize,
            libc::EVFILT_PROC,
            libc::EV_ADD | libc::EV_ONESHOT,
            libc::NOTE_EXIT,
        )
    }

    fn wait(&self, events: &mut [libc::kevent], timeout: Option<Duration>) -> usize {
        let ts = timeout.map(|d| libc::timespec {
            tv_sec: d.as_secs() as libc::time_t,
            tv_nsec: d.subsec_nanos() as libc::c_long,
        });
        let tp = ts.as_ref().map_or(std::ptr::null(), |t| &raw const *t);
        loop {
            // SAFETY: valid kqueue fd, writable events slice, optional timespec.
            let n = unsafe {
                libc::kevent(
                    self.0,
                    std::ptr::null(),
                    0,
                    events.as_mut_ptr(),
                    events.len() as libc::c_int,
                    tp,
                )
            };
            if n >= 0 {
                return n as usize;
            }
            if std::io::Error::last_os_error().kind() != ErrorKind::Interrupted {
                return 0;
            }
        }
    }
}

impl Drop for Kqueue {
    fn drop(&mut self) {
        // SAFETY: owned kqueue fd.
        unsafe {
            libc::close(self.0);
        }
    }
}

fn host_pid(profile: &Path) -> Option<i32> {
    let stream = UnixStream::connect(profile.join("host.sock")).ok()?;
    let pid = peer_pid(&stream)?;
    (pid != std::process::id() as i32).then_some(pid)
}

impl Icon {
    /// None when another process shows the icon already: it is told to look again.
    pub fn claim(root: &Path) -> Option<Self> {
        let mut opts = File::options();
        opts.write(true).create(true).truncate(false).mode(0o600);
        opts.custom_flags(libc::O_NOFOLLOW);
        let lock = opts.open(root.join("menu-bar.lock")).ok()?;
        let meta = lock.metadata().ok()?;
        if !meta.is_file() || meta.uid() != euid() {
            return None;
        }
        let lock = Lock(lock);
        if lock.0.try_lock().is_err() {
            let _ = UnixStream::connect(socket(root));
            return None;
        }
        let sock = socket(root);
        let _ = fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).ok()?;
        let _ = fs::set_permissions(&sock, fs::Permissions::from_mode(0o600));
        listener.set_nonblocking(true).ok()?;
        Some(Self {
            root: root.to_path_buf(),
            lock,
            socket: listener,
        })
    }

    /// Claims the icon only when at least one workspace runs, avoiding a brief flash otherwise.
    pub fn claim_running(root: &Path) -> Option<Self> {
        loop {
            let icon = Self::claim(root)?;
            if !running(root).is_empty() {
                return Some(icon);
            }
            let _ = fs::remove_file(socket(root));
            drop(icon);
            if running(root).is_empty() {
                return None;
            }
        }
    }

    /// Sleeps until a host ends or a new one is announced; returns once none is left and any
    /// Stop in progress has finished. When `test` is `Some`, commands sent to the socket are
    /// answered through it.
    pub fn watch<F: FnMut(&str) -> Option<String>>(mut self, stop: &Stop, mut test: Option<F>) {
        loop {
            {
                let Some(kq) = Kqueue::open() else {
                    return;
                };
                if !kq.watch_read(self.socket.as_raw_fd()) {
                    return;
                }
                let mut watched: Vec<(PathBuf, i32)> = Vec::new();
                // SAFETY: kevent is plain C data; zeroed slots are only read up to `n` written by kevent().
                let mut events = [unsafe { std::mem::zeroed::<libc::kevent>() }; 16];
                loop {
                    let now = running(&self.root);
                    if now.is_empty() {
                        break;
                    }
                    watched.retain(|(p, _)| now.contains(p));
                    let mut pending = false;
                    let mut exited = false;
                    for profile in &now {
                        if watched.iter().any(|(p, _)| p == profile) {
                            continue;
                        }
                        if let Some(pid) = host_pid(profile) {
                            if kq.watch_exit(pid) {
                                watched.push((profile.clone(), pid));
                            } else {
                                exited = true;
                            }
                        } else {
                            pending = true;
                        }
                    }
                    if exited {
                        continue;
                    }
                    let timeout = pending.then_some(Duration::from_millis(25));
                    let n = kq.wait(&mut events, timeout);
                    for ev in &events[..n] {
                        if ev.filter == libc::EVFILT_PROC {
                            let pid = ev.ident as i32;
                            watched.retain(|(_, p)| *p != pid);
                        } else if ev.filter == libc::EVFILT_READ {
                            self.drain_socket(stop, test.as_mut());
                        }
                    }
                }
            }
            stop.wait_idle();
            let _ = fs::remove_file(socket(&self.root));
            let root = self.root.clone();
            drop(self.socket);
            drop(self.lock);
            // A host that started while this one was leaving found the lock still taken.
            if running(&root).is_empty() {
                return;
            }
            stop.clear_stopped();
            match Self::claim(&root) {
                Some(next) => self = next,
                None => return,
            }
        }
    }

    fn drain_socket<F: FnMut(&str) -> Option<String>>(
        &self,
        stop: &Stop,
        mut test: Option<&mut F>,
    ) {
        while let Ok((mut stream, _)) = self.socket.accept() {
            if !same_user(&stream) {
                continue;
            }
            let mut words = String::new();
            if test.is_some() {
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
                let _ = (&stream).take(64).read_to_string(&mut words);
            }
            // Without words, a workspace announces that it started.
            if words.trim().is_empty() {
                stop.clear_stopped();
            } else if let Some(reply) = test.as_mut().and_then(|test| test(words.trim())) {
                let _ = stream.write_all(reply.as_bytes());
            }
        }
    }
}

const IDLE: u8 = 0;
const STOPPING: u8 = 1;
const STOPPED: u8 = 2;

/// Stop HyperIdle: the windows close first, then every running workspace stops. Pressed again
/// meanwhile, it does nothing.
#[derive(Default)]
pub struct Stop {
    state: AtomicU8,
    done: Mutex<()>,
    wake: Condvar,
}

impl Stop {
    pub fn pressed(&self) -> bool {
        self.state.load(Ordering::SeqCst) != IDLE
    }

    /// Resets a finished stop when a new workspace starts before the icon exits.
    pub fn clear_stopped(&self) {
        let _ = self
            .state
            .compare_exchange(STOPPED, IDLE, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Waits for an active Stop to finish stopping its workspaces.
    pub fn wait_idle(&self) {
        let mut guard = self.done.lock().unwrap_or_else(|e| e.into_inner());
        while self.state.load(Ordering::SeqCst) == STOPPING {
            guard = self.wake.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// `false` when it was stopping already. `close` asks every window to close, and `stop`
    /// stops one workspace. As with Stop on the Workspaces screen, a workspace whose window is
    /// still open keeps running, and Stop can then be pressed again.
    pub fn run(
        &self,
        root: &Path,
        patience: Duration,
        close: impl FnOnce(),
        stop: impl Fn(&Path) -> bool + Sync,
    ) -> bool {
        if self
            .state
            .compare_exchange(IDLE, STOPPING, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return false;
        }
        close();
        let deadline = Instant::now() + patience;
        let all = thread::scope(|scope| {
            let stop = &stop;
            let jobs: Vec<_> = running(root)
                .into_iter()
                .map(|profile| {
                    scope.spawn(move || {
                        // Held while the host stops, so no window opens on it meanwhile.
                        let mut opts = File::options();
                        opts.write(true).create(true).truncate(false).mode(0o600);
                        opts.custom_flags(libc::O_NOFOLLOW);
                        let Ok(window) = opts.open(profile.join("window.lock")) else {
                            return false;
                        };
                        let window = Lock(window);
                        while window.0.try_lock().is_err() {
                            if Instant::now() >= deadline {
                                return false;
                            }
                            thread::sleep(Duration::from_millis(50));
                        }
                        stop(&profile)
                    })
                })
                .collect();
            jobs.into_iter()
                .map(|job| job.join().unwrap_or(false))
                .fold(true, |all, one| all && one)
        });
        let next = if all && running(root).is_empty() {
            STOPPED
        } else {
            IDLE
        };
        let _guard = self.done.lock().unwrap_or_else(|e| e.into_inner());
        self.state.store(next, Ordering::SeqCst);
        self.wake.notify_all();
        true
    }
}

#[cfg(test)]
mod tests;
