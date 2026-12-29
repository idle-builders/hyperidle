//! Notices on this Mac, through `UNUserNotificationCenter`. Only an app bundle can post one;
//! anywhere else, and on other systems, every call does nothing.

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{available, post};

#[cfg(not(target_os = "macos"))]
pub fn available() -> bool {
    false
}

/// A notice with the default sound. One with an id already shown replaces it.
#[cfg(not(target_os = "macos"))]
pub fn post(_id: &str, _title: &str, _text: &str) {}
