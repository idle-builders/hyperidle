//! The web views of the app. A generated page runs in a sandbox inside a second sandbox, where
//! the shell's frame policy also blocks the inner page navigating itself to another site. A live
//! page runs in one frame with the rights the old app gave it.
#[cfg(target_os = "macos")]
mod live;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{Embedded, Window, set_page_zoom};
#[cfg(target_os = "macos")]
mod preview;
#[cfg(target_os = "macos")]
pub use preview::{Event, Page, Point, Pointed, Pointing, Preview, Rect};
#[cfg(target_os = "macos")]
mod still;
#[cfg(target_os = "macos")]
pub use still::{Picture, finish_stills, still, still_address};
#[cfg(test)]
mod webkit;
#[cfg(test)]
fn main() {
    #[cfg(target_os = "macos")]
    if let Ok(url) = std::env::var("HYPERIDLE_QUIT_STILL") {
        webkit::quit_still(url);
        return;
    }
    #[cfg(target_os = "macos")]
    preview::verify();
    webkit::verify();
}
