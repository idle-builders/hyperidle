//! What people are told when an agent can't start, can't finish or is paused, and when a
//! message is given up on. A notice that can't be delivered is logged and nothing more.
use crate::{Server, ownership};
use serde_json::{Value, json};
use std::time::Duration;

/// One action as the agent.
struct Door<'a> {
    addr: &'a Server,
    key: &'a str,
    http: ureq::Agent,
}

impl<'a> Door<'a> {
    fn new(addr: &'a Server, key: &'a str) -> Self {
        // The old app's limit for one request.
        let http = crate::server::http(Duration::from_secs(5));
        Self { addr, key, http }
    }
    fn call(&self, action: &str, args: Value) -> Result<Value, ownership::Error> {
        let path = format!("actions/{action}");
        ownership::post(&self.http, self.addr, self.key, &path, args)
    }
    fn say(&self, thread: &str, key: Option<String>, text: &str) {
        let mut args = json!({"threadId": thread, "text": text});
        if let Some(key) = key {
            args["clientKey"] = key.into();
        }
        if let Err(e) = self.call("send_message", args) {
            unposted(thread, &e);
        }
    }
    /// The name on the agent's own record.
    fn name(&self, agent: &str) -> Result<String, ownership::Error> {
        match self.call("open_user", json!({})) {
            Ok(me) => Ok(me["user"]["name"].as_str().unwrap_or(agent).into()),
            Err(ownership::Error::Refused | ownership::Error::Missing) => Ok(agent.into()),
            Err(err) => Err(err),
        }
    }
}

fn unposted(thread: &str, error: &ownership::Error) {
    hyperidle_domain::log::warn(
        "runner",
        "could not post a notice",
        json!({"threadId": thread, "error": error.summary()}),
    );
}

/// The run is over for good: tries are used up, or trying again would not help.
pub(crate) fn could_not_finish(
    addr: &Server,
    key: &str,
    agent: &str,
    thread: &str,
    source: &str,
    reason: &str,
) {
    let door = Door::new(addr, key);
    let name = match door.name(agent) {
        Ok(name) => name,
        Err(e) => return unposted(thread, &e),
    };
    let text = format!("{name} could not finish. {reason}");
    door.say(thread, Some(format!("rfp:{source}:{agent}")), &text);
}

/// The run never began.
pub(crate) fn could_not_start(
    addr: &Server,
    key: &str,
    agent: &str,
    thread: &str,
    source: &str,
    reason: &str,
) {
    let door = Door::new(addr, key);
    let view = match door.call("open_thread", json!({"id": thread})) {
        Ok(view) => view,
        Err(e) => return unposted(thread, &e),
    };
    // Only agents there: nobody to tell, and a message would wake them.
    let people = view["members"].as_array();
    if !people.is_some_and(|m| m.iter().any(|m| m["isAgent"] == false)) {
        return;
    }
    let name = match door.name(agent) {
        Ok(name) => name,
        Err(e) => return unposted(thread, &e),
    };
    let reason = if reason.is_empty() {
        "It could not start due to a configuration or infrastructure error."
    } else {
        reason
    };
    let text = format!("{name} could not start. {reason}");
    door.say(thread, Some(format!("raf:{source}:{agent}")), &text);
}

/// An inbox row the runner stopped trying: tell the thread it came from.
pub(crate) fn gave_up(addr: &Server, key: &str, row: &Value) {
    let door = Door::new(addr, key);
    let thread = match row["reason"].as_str() {
        Some("message") => row["objectId"].as_str().map(str::to_owned),
        Some("review_answered") => row["change"]["objectId"].as_str().map(str::to_owned),
        Some("task_run") => {
            let Some(task) = row["objectId"].as_str() else {
                return;
            };
            match door.call("open_task", json!({"id": task})) {
                Ok(view) => view["task"]["threadId"].as_str().map(str::to_owned),
                Err(e) => return unposted("", &e),
            }
        }
        reason => {
            return hyperidle_domain::log::error(
                "agent-orchestration.runner",
                "inbox row given up, no thread to tell",
                json!({"rowId": row["id"], "reason": reason}),
            );
        }
    };
    if let Some(thread) = thread.filter(|t| !t.is_empty()) {
        door.say(
            &thread,
            None,
            "I couldn't pick this up after several tries.",
        );
    }
}

pub(crate) fn desktop(text: &str) {
    notify("HyperIdle", text);
}

/// A notification on this Mac. Only the app's bundle can post one. Callers log what happened.
fn notify(title: &str, text: &str) {
    #[cfg(target_os = "macos")]
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        // A notification with an id already shown replaces it.
        let id = format!(
            "hyperidle-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let note = rune_notify::Notification::new(id, title)
            .body(text)
            .sound(true);
        rune_notify::post(&note);
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (title, text);
}

/// The app is too old or too new for the server: a notification, and a warning that stays until
/// it is read.
pub fn must_update(text: &str) {
    desktop(text);
    #[cfg(target_os = "macos")]
    if rune_notify::available() {
        warn(text);
    }
}

#[cfg(target_os = "macos")]
fn warn(text: &str) {
    use std::{
        ffi::{CStr, CString, c_char, c_ulong, c_void},
        ptr::null,
    };
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            text: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
        fn CFUserNotificationDisplayNotice(
            timeout: f64,
            flags: c_ulong,
            icon: *const c_void,
            sound: *const c_void,
            localization: *const c_void,
            header: *const c_void,
            message: *const c_void,
            button: *const c_void,
        ) -> i32;
    }
    const UTF8: u32 = 0x0800_0100;
    const CAUTION: c_ulong = 2;
    let Ok(text) = CString::new(text) else { return };
    let string = |s: &CStr| unsafe { CFStringCreateWithCString(null(), s.as_ptr(), UTF8) };
    let strings = [string(c"HyperIdle"), string(&text)];
    if let [title, text] = strings
        && !title.is_null()
        && !text.is_null()
    {
        // SAFETY: both are live strings, and the rest may be null. It returns at once.
        unsafe {
            CFUserNotificationDisplayNotice(
                0.,
                CAUTION,
                null(),
                null(),
                null(),
                title,
                text,
                null(),
            );
        }
    }
    for s in strings {
        if !s.is_null() {
            unsafe { CFRelease(s) };
        }
    }
}
