//! Where and how the window was left, as the old app kept it (client-config.ts).
use rune::WindowPlacement;
use std::{
    cell::RefCell,
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// app.css `.nav-top`: the strip at the top of the window that clears the window buttons and
/// moves the window.
pub const DRAG_TOP: f32 = 36.;
/// app.css `.desktop .wide-bar`: how far a bar starts from the left to clear the window buttons.
pub const BUTTONS_END: f32 = 84.;

/// How long a window must rest after a move or a resize before it is saved.
const REST: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowState {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: f64,
    pub height: f64,
    pub maximized: bool,
    pub full_screen: bool,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: 1280.,
            height: 800.,
            maximized: false,
            full_screen: false,
        }
    }
}

/// A missing or damaged file, or one with any value of the wrong kind, gives the defaults.
pub fn load(file: &Path) -> WindowState {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|text| parse(&text))
        .unwrap_or_default()
}

fn parse(text: &str) -> Option<WindowState> {
    let data = crate::local::json(text)?;
    data.as_object()?;
    let number = |key| match data.get(key) {
        Some(value) => value.as_f64().map(Some),
        None => Some(None),
    };
    let flag = |key| match data.get(key) {
        Some(value) => value.as_bool(),
        None => Some(false),
    };
    let default = WindowState::default();
    Some(WindowState {
        x: number("x")?,
        y: number("y")?,
        width: number("width")?.unwrap_or(default.width),
        height: number("height")?.unwrap_or(default.height),
        maximized: flag("isMaximized")?,
        full_screen: flag("isFullScreen")?,
    })
}

/// A failed write costs only the remembered place.
pub fn save(file: &Path, state: WindowState) {
    let mut fields = String::new();
    for (key, value) in [("x", state.x), ("y", state.y)] {
        if let Some(value) = value {
            fields += &format!("\"{key}\":{value},");
        }
    }
    let _ = std::fs::write(
        file,
        format!(
            "{{{fields}\"width\":{},\"height\":{},\"isMaximized\":{},\"isFullScreen\":{}}}",
            state.width, state.height, state.maximized, state.full_screen
        ),
    );
}

impl From<WindowPlacement> for WindowState {
    fn from(placement: WindowPlacement) -> Self {
        let (x, y) = placement.logical_position();
        let (width, height) = placement.logical_content_size();
        Self {
            x: Some(x),
            y: Some(y),
            width: width.into(),
            height: height.into(),
            // macOS counts a full-screen window as zoomed; Electron does not.
            maximized: placement.maximized && !placement.full_screen,
            full_screen: placement.full_screen,
        }
    }
}

thread_local! {
    /// The one window's, kept apart from its state, which another workspace replaces.
    static KEEPER: RefCell<Keeper> = Default::default();
}

/// Uses the window's keeper. Every window callback runs on the UI thread.
pub fn keeper<T>(f: impl FnOnce(&mut Keeper) -> T) -> T {
    KEEPER.with_borrow_mut(f)
}

/// What the window, once shown, still has to be told.
#[derive(Debug, Default, PartialEq)]
pub struct Correction {
    /// Its content frame, `[x, y, width, height]`.
    pub frame: Option<[f32; 4]>,
    pub maximize: bool,
    pub full_screen: bool,
}

/// main.ts shows the window and then maximizes or full-screens it. Where no display shows the
/// saved place any more, Electron puts the window at the nearest edge of the one it opens on.
fn correction(saved: WindowState, shown: WindowPlacement) -> Correction {
    let mut fix = Correction {
        frame: None,
        maximize: saved.maximized && !saved.full_screen && !shown.maximized,
        full_screen: saved.full_screen && !shown.full_screen,
    };
    let (Some(((left, top), (width, height))), Some(x), Some(y)) =
        (shown.logical_work_area(), saved.x, saved.y)
    else {
        return fix;
    };
    let (width, height) = (f64::from(width), f64::from(height));
    let (right, bottom) = (left + width, top + height);
    let gone = x >= right || y >= bottom || x + saved.width <= left || y + saved.height <= top;
    if gone {
        let fit = |at: f64, size: f64, from: f64, to: f64| at.min(to - size).max(from);
        let place = (
            fit(x, saved.width, left, right),
            fit(y, saved.height, top, bottom),
        );
        fix.frame = Some([place.0, place.1, saved.width, saved.height].map(|v| v as f32));
    }
    fix
}

/// Follows one window and writes its file.
#[derive(Default)]
pub struct Keeper {
    file: PathBuf,
    /// The folder of the open workspace, which keeps its own zoom.
    zoom_dir: PathBuf,
    /// What the window opened from, until it has shown.
    opening: Option<WindowState>,
    seen: Option<WindowState>,
    due: Option<Instant>,
    /// The zoom, as a level (`menus::Zoom`).
    zoom: f64,
}

fn read_zoom(folder: &Path) -> f64 {
    fs::read_to_string(folder.join("zoom"))
        .ok()
        .and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|level| level.is_finite())
        .map_or(0., crate::menus::clamp)
}

impl Keeper {
    pub fn new(folder: &Path) -> Self {
        Self {
            file: folder.join("window.json"),
            zoom_dir: folder.to_path_buf(),
            zoom: read_zoom(folder),
            ..Default::default()
        }
    }

    pub fn zoom(&self) -> f64 {
        self.zoom
    }

    /// Another workspace opened in the window, which stays where it is.
    pub fn switch_zoom(&mut self, folder: &Path) {
        self.zoom_dir = folder.to_path_buf();
        self.zoom = read_zoom(folder);
    }

    /// A failed write costs only the remembered zoom.
    pub fn set_zoom(&mut self, level: f64) {
        self.zoom = level;
        let _ = fs::write(self.zoom_dir.join("zoom"), level.to_string());
    }

    /// What to open the window from.
    pub fn open(&mut self) -> WindowState {
        let state = load(&self.file);
        self.opening = Some(state);
        state
    }

    pub fn correct(&mut self, shown: WindowPlacement) -> Correction {
        self.opening
            .take()
            .map(|saved| correction(saved, shown))
            .unwrap_or_default()
    }

    /// The window moved, resized or changed state. Returns when to call [`Self::tick`].
    pub fn placed(&mut self, state: WindowState, now: Instant) -> Option<Duration> {
        let full_screen = self
            .seen
            .replace(state)
            .is_some_and(|seen| seen.full_screen != state.full_screen);
        if full_screen {
            self.close();
            self.due = None;
            return None;
        }
        self.due = Some(now + REST);
        Some(REST)
    }

    /// Writes once the window has rested; returns how long it still has to.
    pub fn tick(&mut self, now: Instant) -> Option<Duration> {
        let left = self.due?.saturating_duration_since(now);
        if !left.is_zero() {
            return Some(left);
        }
        self.close();
        self.due = None;
        None
    }

    /// Writes where the window is now.
    pub fn close(&self) {
        if let Some(state) = self.seen {
            save(&self.file, state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("hi-window-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Dir(dir)
        }
        fn file(&self, text: &str) -> PathBuf {
            let file = self.0.join("window.json");
            std::fs::write(&file, text).unwrap();
            file
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_missing_or_damaged_file_gives_the_defaults() {
        let dir = Dir::new("damaged");
        assert_eq!(load(&dir.0.join("window.json")), WindowState::default());
        assert_eq!(load(&dir.file("NOT_VALID_JSON{{{")), WindowState::default());
        assert_eq!(load(&dir.file("[1]")), WindowState::default());
        assert_eq!(load(&dir.file("null")), WindowState::default());
    }

    #[test]
    fn a_saved_file_is_read_back() {
        let dir = Dir::new("read");
        let file = dir.file(
            r#"{"x":100,"y":50,"width":1440,"height":900,"isMaximized":false,"isFullScreen":false}"#,
        );
        assert_eq!(
            load(&file),
            WindowState {
                x: Some(100.),
                y: Some(50.),
                width: 1440.,
                height: 900.,
                ..Default::default()
            }
        );
    }

    #[test]
    fn what_is_left_out_is_the_default() {
        let dir = Dir::new("partial");
        assert_eq!(load(&dir.file("{}")), WindowState::default());
        assert_eq!(
            load(&dir.file(r#"{"x":-20,"isMaximized":true,"other":1}"#)),
            WindowState {
                x: Some(-20.),
                maximized: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn one_wrong_value_gives_all_the_defaults() {
        let dir = Dir::new("wrong");
        for wrong in [
            r#"{"x":null,"width":1440}"#,
            r#"{"y":"50","width":1440}"#,
            r#"{"width":"wide","height":900}"#,
            r#"{"height":null,"width":1440}"#,
            r#"{"width":1440,"isMaximized":"yes"}"#,
            r#"{"width":1440,"isFullScreen":1}"#,
        ] {
            assert_eq!(load(&dir.file(wrong)), WindowState::default(), "{wrong}");
        }
    }

    #[test]
    fn saving_writes_a_file_that_reads_back() {
        let dir = Dir::new("save");
        let file = dir.0.join("window.json");
        let state = WindowState {
            x: Some(-1200.),
            y: Some(25.5),
            width: 900.,
            height: 600.,
            maximized: true,
            full_screen: true,
        };
        save(&file, state);
        assert_eq!(load(&file), state);
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(crate::local::json(&text).is_some(), "{text}");
        save(&file, WindowState::default());
        assert_eq!(load(&file), WindowState::default());
    }

    #[test]
    fn a_window_is_saved_once_it_rests_at_once_on_full_screen_and_on_closing() {
        let dir = Dir::new("keeper");
        let mut keeper = Keeper::new(&dir.0);
        let at = |x, full_screen| WindowState {
            x: Some(x),
            y: Some(0.),
            full_screen,
            ..Default::default()
        };
        let start = Instant::now();
        let ms = |ms| start + Duration::from_millis(ms);
        keeper.close();
        assert!(!dir.0.join("window.json").exists());

        assert_eq!(keeper.placed(at(1., false), ms(0)), Some(REST));
        assert_eq!(keeper.placed(at(2., false), ms(300)), Some(REST));
        assert_eq!(keeper.tick(ms(500)), Some(Duration::from_millis(300)));
        assert_eq!(load(&keeper.file), WindowState::default());
        assert_eq!(keeper.tick(ms(800)), None);
        assert_eq!(load(&keeper.file), at(2., false));

        assert_eq!(keeper.placed(at(3., true), ms(900)), None);
        assert_eq!(load(&keeper.file), at(3., true));
        assert_eq!(keeper.placed(at(4., false), ms(1000)), None);
        assert_eq!(load(&keeper.file), at(4., false));

        keeper.placed(at(5., false), ms(1100));
        keeper.close();
        assert_eq!(load(&keeper.file), at(5., false));
    }

    #[test]
    fn a_shown_window_is_maximized_or_brought_back_as_the_old_one_was() {
        // A 1920x1080 display at scale 2, under its menu bar.
        let shown = WindowPlacement {
            scale: 2.,
            work_area: Some(((0, 50), (3840, 1934))),
            ..Default::default()
        };
        let at = |x, y| WindowState {
            x: Some(x),
            y: Some(y),
            width: 900.,
            height: 600.,
            ..Default::default()
        };
        let moved = |x, y| correction(at(x, y), shown).frame.map(|f| (f[0], f[1]));
        // A first window stays where the Mac centres it.
        assert_eq!(correction(WindowState::default(), shown).frame, None);
        // Still in sight, even partly: macOS itself keeps it there.
        assert_eq!(moved(100., 100.), None);
        assert_eq!(moved(1800., -500.), None);
        assert_eq!(moved(9000., 100.), Some((1020., 100.)));
        assert_eq!(moved(-5000., 9000.), Some((0., 392.)));

        let maximized = WindowState {
            maximized: true,
            ..at(0., 25.)
        };
        assert_eq!(
            correction(maximized, shown),
            Correction {
                frame: None,
                maximize: true,
                full_screen: false,
            }
        );
        let full = WindowState {
            full_screen: true,
            ..maximized
        };
        assert_eq!(
            correction(full, shown),
            Correction {
                frame: None,
                maximize: false,
                full_screen: true,
            }
        );
        let already_full = WindowPlacement {
            full_screen: true,
            ..shown
        };
        assert_eq!(correction(full, already_full), Correction::default());

        let zoomed = WindowPlacement {
            maximized: true,
            full_screen: true,
            ..shown
        };
        assert!(!WindowState::from(zoomed).maximized);
    }

    #[test]
    fn the_strip_and_the_empty_page_move_the_window_and_forms_and_lists_do_not() {
        use rune::{Env, Runtime, TitlebarAction::Drag};
        let open = |state| {
            let mut rt = Runtime::new(state, crate::view, (1280., 800.), Env::new(false, 2.));
            rt.frame(1. / 60.);
            rt
        };
        let press = |rt: &mut Runtime<crate::State>, x, y| {
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1. / 60.);
            rt.take_titlebar_action()
        };
        // Between two elements that stand one above the other.
        let gap = |rt: &Runtime<crate::State>, above: &str, below: &str| {
            let rect = |key: &str| {
                let all = rt.elements();
                all.iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap()
                    .rect
            };
            let (a, b) = (rect(above), rect(below));
            (a[0] + 10., (a[1] + a[3] + b[1]) / 2.)
        };

        let dir = Dir::new("drag");
        let mut state = crate::initial(dir.0.clone());
        state.status = Err(crate::api::OFFLINE);
        assert_eq!(press(&mut open(state), 200., 18.), Some(Drag));

        let mut state = crate::initial(dir.0.clone());
        state.status = Ok(crate::app::Session {
            link: crate::local::Connection {
                workspace: "ws".into(),
                boot: "boot".into(),
                endpoint: crate::local::Endpoint::Local(1),
                key: "k".into(),
            },
            user: String::new(),
        });
        let mut rt = open(state);
        assert_eq!(press(&mut rt, 600., 700.), Some(Drag));
        let (x, y) = gap(&rt, "name", "company");
        assert_eq!(press(&mut rt, x, y), None);

        #[cfg(target_os = "macos")]
        {
            for (i, name) in ["Local", "Local2"].into_iter().enumerate() {
                let path = dir.0.join(name);
                std::fs::create_dir(&path).unwrap();
                let id = format!("550e8400-e29b-41d4-a716-44665544000{i}");
                std::fs::write(path.join("workspace-id"), id).unwrap();
                std::fs::write(path.join("key"), "demo").unwrap();
            }
            let mut state = crate::initial(dir.0.clone());
            state.navigation.welcome = Some(crate::onboarding::Welcome::new(&dir.0));
            let mut rt = open(state);
            assert_eq!(press(&mut rt, 10., 10.), Some(Drag));
            let (x, y) = gap(&rt, "workspace-0", "workspace-1");
            assert_eq!(press(&mut rt, x, y), None);
        }
    }

    #[test]
    fn splash_chooses_the_old_sentence_for_local_and_shared_profiles() {
        let dir = Dir::new("splash");
        assert_eq!(
            crate::design::splash::waiting(&dir.0),
            crate::design::splash::STARTING
        );
        assert!(crate::design::splash::is_waiting(
            crate::design::splash::STARTING
        ));
        assert!(crate::design::splash::is_waiting(
            crate::design::splash::CONNECTING
        ));
        assert!(!crate::design::splash::is_waiting(crate::api::OFFLINE));

        std::fs::write(dir.0.join("joined.json"), "{}").unwrap();
        assert_eq!(
            crate::design::splash::waiting(&dir.0),
            crate::design::splash::CONNECTING
        );
    }
}
