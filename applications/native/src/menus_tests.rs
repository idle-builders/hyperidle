//! app-menu.test.ts for the menus this app writes itself, and the zoom. The app, Edit and Window
//! menus are Rune's and AppKit's: they exist only in a running app.
use super::*;
use rune::{MenuLocation, Runtime};
use std::path::PathBuf;

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("hi-menus-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        window_state::keeper(|k| *k = window_state::Keeper::new(&dir));
        Dir(dir)
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn titles(menu: &str) -> Vec<String> {
    items()
        .iter()
        .filter(|i| *i.location() == MenuLocation::Named(menu.into()))
        .map(|i| {
            if i.is_separator() {
                "---".into()
            } else {
                i.title().into()
            }
        })
        .collect()
}

#[test]
fn view_and_help_hold_the_old_items_in_the_old_order_with_their_shortcuts() {
    assert_eq!(
        titles("View"),
        [
            "Actual Size",
            "Zoom In",
            "Zoom Out",
            "---",
            "Toggle Full Screen"
        ]
    );
    assert_eq!(
        titles("Help"),
        [
            "Open Logs Folder",
            "Open Data Folder",
            "---",
            "Report a problem"
        ]
    );
    let keys: Vec<_> = items()
        .iter()
        .filter_map(|i| {
            i.key_equivalent_shortcut()
                .map(|k| (i.title().to_owned(), k.clone()))
        })
        .collect();
    assert_eq!(keys.len(), 4, "a shortcut that does not parse is left out");
}

/// Picks a Help item as the menu does. A headless run opens nothing and keeps what was asked.
fn pick(rt: &mut Runtime<crate::State>, title: &str) {
    let item = items().into_iter().find(|i| i.title() == title).unwrap();
    rt.update(|s, tx| assert!(item.invoke(s, tx)));
    rt.frame(0.);
}

#[test]
fn help_opens_the_open_workspaces_folders_with_spaces_and_a_filled_in_issue() {
    let dir = Dir::new("help");
    // Use a folder name with spaces that does not exist yet (as on first Welcome launch).
    let spaced = dir.0.join("HyperIdle Development");
    let mut state = crate::initial(spaced.clone());
    state.status = Err(crate::api::OFFLINE);
    let mut rt = Runtime::new(state, crate::view, (1200., 800.), rune::Env::new(false, 2.));
    rt.frame(0.);
    let opened = |rt: &mut Runtime<crate::State>| -> Vec<PathBuf> {
        rt.take_path_requests()
            .into_iter()
            .map(|r| r.path)
            .collect()
    };
    pick(&mut rt, "Open Data Folder");
    assert_eq!(opened(&mut rt), [spaced.clone()]);
    assert!(spaced.is_dir(), "Open Data Folder creates missing folder");
    pick(&mut rt, "Open Logs Folder");
    assert_eq!(opened(&mut rt), [spaced.join("logs")]);
    assert!(spaced.join("logs").is_dir());

    pick(&mut rt, "Report a problem");
    let urls = rt.take_url_requests();
    assert_eq!(urls.len(), 1);
    let url = &urls[0];
    assert!(
        url.starts_with("https://github.com/idle-builders/hyperidle/issues/new?"),
        "{url}"
    );
    assert!(url.contains("title=Bug+report&body="), "{url}");
    assert!(!url.contains("labels="), "no labels param: {url}");
    let body_encoded = url.split_once("&body=").unwrap().1.replace('+', " ");
    let body = percent_encoding::percent_decode_str(&body_encoded)
        .decode_utf8()
        .unwrap();
    assert!(
        body.contains(&format!(
            "**Version**: {}\n**OS**: darwin",
            crate::version()
        )),
        "{body}"
    );
    assert!(body.contains("Help → Open Logs Folder"), "{body}");
    assert_eq!(crate::version(), "1.0.0");
}

#[test]
fn zoom_moves_by_half_a_level_stops_at_the_limits_and_is_remembered() {
    let dir = Dir::new("zoom");
    let level = || window_state::keeper(|k| k.zoom());
    zoom(Zoom::In);
    zoom(Zoom::In);
    assert_eq!(level(), 1.);
    assert!((factor() - 1.2).abs() < 1e-9);
    zoom(Zoom::Out);
    assert_eq!(level(), 0.5);
    zoom(Zoom::Reset);
    assert_eq!((level(), factor()), (0., 1.));

    for _ in 0..30 {
        zoom(Zoom::In);
    }
    assert!((factor() - 5.).abs() < 1e-9);
    // Electron steps on from the limit, not from the last half step before it.
    zoom(Zoom::Out);
    assert!((factor() - 5. / 1.2_f64.sqrt()).abs() < 1e-9);
    for _ in 0..40 {
        zoom(Zoom::Out);
    }
    assert!((factor() - 0.25).abs() < 1e-9);

    let left = level();
    window_state::keeper(|k| *k = window_state::Keeper::new(&dir.0));
    assert_eq!(level(), left, "kept over a restart");
    std::fs::write(dir.0.join("zoom"), " 1.5\n").unwrap();
    window_state::keeper(|k| *k = window_state::Keeper::new(&dir.0));
    assert_eq!(level(), 1.5, "trailing newline is accepted");
    for bad in ["NaN", "inf", "-inf", "garbage", ""] {
        std::fs::write(dir.0.join("zoom"), bad).unwrap();
        window_state::keeper(|k| *k = window_state::Keeper::new(&dir.0));
        assert_eq!(level(), 0., "damaged file {bad:?} falls back to 0");
    }
}

#[test]
fn each_workspace_keeps_its_own_zoom() {
    let dir = Dir::new("switch");
    let a = dir.0.join("Local");
    let b = dir.0.join("Local2");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(a.join("zoom"), "2").unwrap();
    std::fs::write(b.join("zoom"), "-1.5").unwrap();

    window_state::keeper(|k| *k = window_state::Keeper::new(&dir.0));
    assert_eq!(window_state::keeper(|k| k.zoom()), 0.);

    #[cfg(target_os = "macos")]
    {
        switch_folder(&a);
        assert_eq!(window_state::keeper(|k| k.zoom()), 2.);
        zoom(Zoom::In);
        assert_eq!(
            std::fs::read_to_string(a.join("zoom")).unwrap(),
            "2.5",
            "writes go to the active workspace folder"
        );
        assert!(
            !dir.0.join("zoom").exists(),
            "window folder's zoom untouched"
        );

        switch_folder(&b);
        assert_eq!(window_state::keeper(|k| k.zoom()), -1.5);
        switch_folder(&dir.0);
        assert_eq!(window_state::keeper(|k| k.zoom()), 0.);
    }
}

#[test]
fn at_every_zoom_the_window_is_laid_out_for_it_and_a_click_lands() {
    let dir = Dir::new("extremes");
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
    let mut rt = Runtime::new(state, crate::view, (1280., 800.), rune::Env::new(false, 2.));
    rt.frame(0.);
    assert_eq!(rt.zoom(), 1.);

    let set_factor = |rt: &mut Runtime<crate::State>, target: f64| {
        let level = target.ln() / 1.2_f64.ln();
        rt.update(|_, _| {
            window_state::keeper(|k| k.set_zoom(level));
        });
        rt.frame(1. / 60.);
    };

    for target in [0.25_f64, 0.5, 1.2, 2.0, 5.0, 1.0] {
        set_factor(&mut rt, target);
        assert!(
            (f64::from(rt.zoom()) - target).abs() < 1e-4,
            "zoom={target}, got {}",
            rt.zoom()
        );
        let (vw, vh) = rt.viewport();
        assert!(
            (vw - 1280. / target as f32).abs() < 1.0 && (vh - 800. / target as f32).abs() < 1.0,
            "viewport at {target} should be window/zoom, got ({vw}, {vh})"
        );
        // Hit-testing at the field's view-point coordinates focuses it cleanly at every zoom.
        let rect = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("name"))
            .expect("name input mounted")
            .rect;
        let cx = rect[0] + rect[2] / 2.;
        let cy = rect[1] + rect[3] / 2.;
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(1. / 60.);
        let focused = rt
            .elements()
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key);
        assert_eq!(
            focused.as_deref(),
            Some("name"),
            "hit test failed at zoom {target}"
        );
    }
}
