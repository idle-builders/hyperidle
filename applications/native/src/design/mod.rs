//! The design system: the tokens, the fonts, the chosen look and the controls.

// The screens rebuilt later take up the controls only the gallery draws today.
#[cfg_attr(not(any(test, debug_assertions)), allow(dead_code))]
pub mod compose;
#[cfg_attr(not(any(test, debug_assertions)), allow(dead_code))]
pub mod content;
#[cfg(test)]
mod content_tests;
#[cfg_attr(not(any(test, debug_assertions)), allow(dead_code))]
pub mod controls;
pub mod doc;
#[cfg(any(debug_assertions, test))]
pub mod gallery;
#[cfg(any(debug_assertions, test))]
mod gallery_nav;
#[cfg(any(debug_assertions, test))]
mod gallery_page;
pub mod graph;
#[cfg_attr(not(any(test, debug_assertions)), allow(dead_code))]
pub mod icons;
#[cfg_attr(not(any(test, debug_assertions)), allow(dead_code))]
pub mod marks;
#[cfg_attr(not(test), allow(dead_code))]
pub mod nav;
#[cfg_attr(not(test), allow(dead_code))]
pub mod page;
#[cfg(test)]
mod page_tests;
pub mod splash;
#[cfg_attr(not(test), allow(dead_code))]
pub mod surfaces;
#[cfg(test)]
mod surfaces_tests;
#[cfg(test)]
mod tests;
mod tokens;

pub use tokens::{FONT_MONO, FONT_UI, Theme};

use rune::{ColorScheme, FontSmoothing};
use std::{cell::Cell, fs, path::Path};

/// The old app's font files. Weights 550 and 600 have none: as the browser, Rune draws them
/// with the 700 face.
pub const FONTS: &[&[u8]] = &[
    include_bytes!("fonts/space-grotesk-400.woff2"),
    include_bytes!("fonts/space-grotesk-500.woff2"),
    include_bytes!("fonts/space-grotesk-700.woff2"),
    include_bytes!("fonts/space-mono-400.woff2"),
];

/// Grayscale text, as the old app's `-webkit-font-smoothing: antialiased`.
pub const SMOOTHING: FontSmoothing = FontSmoothing::Off;

thread_local! {
    static THEME: Cell<Theme> = Cell::new(Theme::light());
}

/// The theme of the frame being drawn.
pub fn theme() -> Theme {
    THEME.get()
}

/// Sets the theme for this frame. The root view calls it before anything reads [`theme`].
pub fn apply(look: Look, system_dark: bool, reduced_transparency: bool) -> Theme {
    let dark = match look {
        Look::Light => false,
        Look::Dark => true,
        Look::System => system_dark,
    };
    let mut theme = if dark { Theme::dark() } else { Theme::light() };
    if reduced_transparency {
        theme = theme.without_transparency();
    }
    THEME.set(theme);
    theme
}

/// How the app looks, kept in the profile.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    Light,
    Dark,
    #[default]
    System,
}

impl Look {
    pub const ALL: [Look; 3] = [Look::Light, Look::Dark, Look::System];

    /// The old app's words, which are also what is saved.
    pub fn label(self) -> &'static str {
        match self {
            Look::Light => "Light",
            Look::Dark => "Dark",
            Look::System => "Like this computer",
        }
    }

    /// The window's own chrome in this look.
    pub fn scheme(self) -> ColorScheme {
        match self {
            Look::Light => ColorScheme::Light,
            Look::Dark => ColorScheme::Dark,
            Look::System => ColorScheme::System,
        }
    }

    pub fn load(profile: &Path) -> Look {
        let saved = fs::read_to_string(profile.join("look")).unwrap_or_default();
        Look::ALL
            .into_iter()
            .find(|look| look.label() == saved)
            .unwrap_or_default()
    }

    /// Without a profile, or when the write fails, the choice holds until the app closes, as
    /// in a browser that keeps nothing.
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    pub fn save(self, profile: &Path) {
        if profile.is_absolute() {
            let _ = fs::write(profile.join("look"), self.label());
        }
    }
}
