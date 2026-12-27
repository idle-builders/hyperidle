//! HyperIdle in the menu bar while a workspace runs, as main.ts's tray did.
//! It is its own app inside HyperIdle.app: macOS would otherwise take it for HyperIdle
//! itself, and opening HyperIdle would only wake the icon.

#[cfg(target_os = "macos")]
mod mac;

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
}
