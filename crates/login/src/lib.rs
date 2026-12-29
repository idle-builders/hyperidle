//! macOS keeps this choice, so System Settings and the switch always agree.
#![cfg(target_os = "macos")]
use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
use objc2_foundation::{NSDate, NSError, NSString, NSTimeZone};

#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

const PLIST: &str = "login.plist";
// SMAppServiceStatus.
const ENABLED: isize = 1;
const REQUIRES_APPROVAL: isize = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Login {
    Off,
    On,
    /// Chosen here, but switched off for this app in System Settings.
    Blocked,
}

// SAFETY of every message here: `SMAppService` declares it with these argument and return types.
fn service() -> Retained<AnyObject> {
    let plist = NSString::from_str(PLIST);
    unsafe { msg_send![class!(SMAppService), agentServiceWithPlistName: &*plist] }
}

fn raw_status() -> isize {
    unsafe { msg_send![&*service(), status] }
}

/// None outside an app bundle, where there is nothing macOS could start.
pub fn status() -> Option<Login> {
    let exe = std::env::current_exe().ok()?;
    let agents = exe.parent()?.parent()?.join("Library/LaunchAgents");
    if !agents.join(PLIST).is_file() {
        return None;
    }
    Some(match raw_status() {
        ENABLED => Login::On,
        REQUIRES_APPROVAL => Login::Blocked,
        _ => Login::Off,
    })
}

/// Ask `status` whether it worked: a blocked choice also reports an error here.
pub fn set(on: bool) {
    let service = service();
    let _: Result<(), Retained<NSError>> = unsafe {
        if on {
            msg_send![&*service, registerAndReturnError: _]
        } else {
            msg_send![&*service, unregisterAndReturnError: _]
        }
    };
}

pub fn open_settings() {
    unsafe { msg_send![class!(SMAppService), openSystemSettingsLoginItems] }
}

/// The Mac's offset from UTC, in seconds, at an instant: dates are shown in local time.
pub fn utc_offset_secs(at_ms: i64) -> i64 {
    let at = NSDate::dateWithTimeIntervalSince1970(at_ms as f64 / 1000.);
    NSTimeZone::systemTimeZone().secondsFromGMTForDate(&at) as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2::{runtime::Bool, sel};

    #[test]
    fn a_program_outside_an_app_bundle_has_no_login_choice() {
        assert_eq!(status(), None);
        // What macOS says of a service it cannot find: `SMAppServiceStatusNotFound`.
        assert_eq!(raw_status(), 3);
    }

    /// Calling these would change what starts at login, so they are only checked against what
    /// the system declares.
    #[test]
    fn the_calls_that_change_something_match_what_the_system_declares() {
        let class = class!(SMAppService);
        for call in [
            sel!(registerAndReturnError:),
            sel!(unregisterAndReturnError:),
        ] {
            class
                .verify_sel::<(*mut *mut NSError,), Bool>(call)
                .unwrap();
        }
        let meta = class.metaclass();
        meta.verify_sel::<(), ()>(sel!(openSystemSettingsLoginItems))
            .unwrap();
    }
}
