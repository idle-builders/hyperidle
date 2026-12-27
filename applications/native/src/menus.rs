//! The menus at the top of the screen (app-menu.ts) and what they do. Rune makes the app, Edit
//! and Window menus; View and Help are added here. `hyperidle_menu::tidy_menu_bar` finishes the
//! macOS menu bar.
use crate::{State, window_state};
use rune::{Label, MenuItem, Shortcut, Tx};

const ISSUES: &str = "https://github.com/idle-builders/hyperidle/issues/new";

/// Electron's `resetZoom`, `zoomIn` and `zoomOut` roles move Chromium's zoom level by half
/// a step, and Chromium shows a level as 1.2^level, held between 25 % and 500 %.
#[derive(Clone, Copy)]
enum Zoom {
    Reset,
    In,
    Out,
}

impl Zoom {
    fn from(self, level: f64) -> f64 {
        match self {
            Self::Reset => 0.,
            Self::In => clamp(level + 0.5),
            Self::Out => clamp(level - 0.5),
        }
    }
}

pub fn clamp(level: f64) -> f64 {
    let level_of = |factor: f64| factor.ln() / 1.2_f64.ln();
    level.clamp(level_of(0.25), level_of(5.))
}

/// How many times its size everything is drawn.
pub fn factor() -> f64 {
    1.2_f64.powf(window_state::keeper(|k| k.zoom()))
}

fn zoom(step: Zoom) {
    window_state::keeper(|k| k.set_zoom(step.from(k.zoom())));
    #[cfg(target_os = "macos")]
    hyperidle_viewer::set_page_zoom(factor());
}

/// Another workspace opened: its zoom is shown.
#[cfg(target_os = "macos")]
pub fn switch_folder(folder: &std::path::Path) {
    window_state::keeper(|k| k.switch_zoom(folder));
    hyperidle_viewer::set_page_zoom(factor());
}

/// Rune's own labels as Electron words them.
pub fn name(label: Label<'_>) -> Option<String> {
    Some(match label {
        Label::About(_) => "About HyperIdle".into(),
        Label::Hide(_) => "Hide HyperIdle".into(),
        Label::Quit(_) => "Quit HyperIdle".into(),
        Label::Close => "Close Window".into(),
        _ => return None,
    })
}

fn item(menu: &str, title: &str, keys: &str, action: fn(&mut State, &mut Tx)) -> MenuItem<State> {
    let item = MenuItem::new(title, action).menu(menu);
    match keys.parse::<Shortcut>() {
        Ok(keys) => item.key_equivalent(keys),
        Err(_) => item,
    }
}

fn separator(menu: &str) -> MenuItem<State> {
    MenuItem::separator().menu(menu)
}

/// The View and Help menus, in order. The old app's Reload and Developer Tools, shown only by
/// a development run, have nothing to act on here.
pub fn items() -> Vec<MenuItem<State>> {
    vec![
        item("View", "Actual Size", "cmd+0", |_, _| zoom(Zoom::Reset)),
        item("View", "Zoom In", "cmd+equal", |_, _| zoom(Zoom::In)),
        item("View", "Zoom Out", "cmd+-", |_, _| zoom(Zoom::Out)),
        separator("View"),
        item("View", "Toggle Full Screen", "cmd+ctrl+f", |_, tx| {
            tx.toggle_full_screen()
        }),
        item("Help", "Open Logs Folder", "", |s, tx| {
            let logs = s.profile.join("logs");
            // The welcome screen's folder has none until something writes there.
            let _ = std::fs::create_dir_all(&logs);
            let _ = tx.open_path(logs);
        }),
        item("Help", "Open Data Folder", "", |s, tx| {
            let _ = std::fs::create_dir_all(&s.profile);
            let _ = tx.open_path(&s.profile);
        }),
        separator("Help"),
        item("Help", "Report a problem", "", |_, tx| {
            let _ = tx.open_url(&problem_url());
        }),
    ]
}

/// A new GitHub issue, filled in as app-menu.ts fills it.
fn problem_url() -> String {
    let body = [
        &format!("**Version**: {}", crate::version()),
        "**OS**: darwin",
        "",
        "**What happened**:",
        "",
        "**Steps to reproduce**:",
        "",
        "**Logs**: attach relevant logs from Help → Open Logs Folder in the desktop app",
    ]
    .join("\n");
    format!("{ISSUES}?title={}&body={}", form("Bug report"), form(&body))
}

/// `URLSearchParams`' encoding.
fn form(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b' ' => "+".into(),
            b'*' | b'-' | b'.' | b'_' => char::from(b).to_string(),
            b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
#[path = "menus_tests.rs"]
mod tests;
