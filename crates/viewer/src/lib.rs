//! The generated page runs in a sandbox inside a second sandbox. The shell's
//! frame policy also blocks the inner page navigating itself to another site.
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{Embedded, Window};
#[cfg(test)]
mod webkit;
#[cfg(test)]
fn main() {
    #[cfg(target_os = "macos")]
    pointer::verify();
    webkit::verify();
}

#[cfg(target_os = "macos")]
mod pointer;
#[cfg(target_os = "macos")]
pub use pointer::Point;
