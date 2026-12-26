//! macOS keeps this choice, so System Settings and the switch always agree.
#![cfg(target_os = "macos")]
use objc2::rc::Retained;
use objc2_foundation::{NSDate, NSString, NSTimeZone};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

const PLIST: &str = "login.plist";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Login {
    Off,
    On,
    /// Chosen here, but switched off for this app in System Settings.
    Blocked,
}

fn service() -> Retained<SMAppService> {
    unsafe { SMAppService::agentServiceWithPlistName(&NSString::from_str(PLIST)) }
}

/// None outside an app bundle, where there is nothing macOS could start.
pub fn status() -> Option<Login> {
    let exe = std::env::current_exe().ok()?;
    let agents = exe.parent()?.parent()?.join("Library/LaunchAgents");
    if !agents.join(PLIST).is_file() {
        return None;
    }
    Some(match unsafe { service().status() } {
        SMAppServiceStatus::Enabled => Login::On,
        SMAppServiceStatus::RequiresApproval => Login::Blocked,
        _ => Login::Off,
    })
}

/// Ask `status` whether it worked: a blocked choice also reports an error here.
pub fn set(on: bool) {
    let service = service();
    let _ = unsafe {
        if on {
            service.registerAndReturnError()
        } else {
            service.unregisterAndReturnError()
        }
    };
}

pub fn open_settings() {
    unsafe { SMAppService::openSystemSettingsLoginItems() }
}

/// The Mac's offset from UTC, in seconds, at an instant: dates are shown in local time.
pub fn utc_offset_secs(at_ms: i64) -> i64 {
    let at = NSDate::dateWithTimeIntervalSince1970(at_ms as f64 / 1000.);
    NSTimeZone::systemTimeZone().secondsFromGMTForDate(&at) as i64
}
