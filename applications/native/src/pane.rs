//! The pane the address names with `?app=`: the app beside the page, until it is closed
//! (Apps.tsx `AppPane`).

use crate::{
    State,
    design::{content, controls, surfaces},
    load::Load,
    reader::object,
    route::{AppRef, Route},
};
use hyperidle_domain::app_page;
use rune::{El, Tx, col, el};
use serde_json::Value;

pub struct Pane {
    app: AppRef,
    /// Workspace and person it was read for.
    owner: (String, String),
    load: Load,
    tried: bool,
    #[cfg(target_os = "macos")]
    frame: Option<Frame>,
}

/// The running page and the place in the window it runs in.
#[cfg(target_os = "macos")]
pub(crate) struct Frame {
    pub(crate) html: String,
    /// Above `slot`, so that it goes before the place it runs in.
    running: Option<hyperidle_viewer::Embedded>,
    slot: rune::NativeView,
}

#[cfg(target_os = "macos")]
impl Frame {
    pub(crate) fn new(html: String) -> Self {
        use rune::raw_window_handle::HasWindowHandle;
        let slot = rune::NativeView::new();
        let running = slot
            .window_handle()
            .ok()
            .and_then(|host| hyperidle_viewer::Embedded::open(host, &html));
        Self {
            html,
            slot,
            running,
        }
    }
}

/// What the last answer says the pane holds.
#[derive(Default)]
struct Shown {
    title: String,
    /// The page to run.
    page: Option<String>,
    /// Why there is none, once that is known.
    none: Option<String>,
}

fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str()
}

/// The page under `body`, if `format` says it is one.
fn html(value: &Value, format: &str, body: &str) -> Option<String> {
    (text(value, format) == Some("html"))
        .then(|| text(value, body))
        .flatten()
        .map(str::to_owned)
}

// An empty HTML string is itself the heading, but opens no frame.
fn page_title(page: Option<&str>, fallback: &str) -> String {
    match page {
        Some("") => String::new(),
        html => html
            .and_then(app_page::title)
            .unwrap_or_else(|| fallback.to_owned()),
    }
}

fn shown(app: &AppRef, data: Option<&Value>) -> Shown {
    match app {
        AppRef::Document(_) => {
            let Some(doc) = data.and_then(|d| d.get("document")) else {
                return Shown::default();
            };
            let title = text(doc, "title").unwrap_or_default().to_owned();
            let is_app = text(doc, "format") == Some("html");
            Shown {
                page: is_app.then(|| text(doc, "body").unwrap_or_default().to_owned()),
                none: (!is_app).then(|| format!("“{title}” is a document, not an app.")),
                title,
            }
        }
        AppRef::Task(_) => {
            let Some(task) = data.and_then(|d| d.as_array()?.first()) else {
                return Shown::default();
            };
            let name = text(task, "title").unwrap_or_default();
            let page = html(task, "descriptionFormat", "description");
            Shown {
                title: page_title(page.as_deref(), name),
                none: page
                    .as_deref()
                    .is_none_or(str::is_empty)
                    .then(|| format!("“{name}” has no app.")),
                page: page.filter(|html| !html.is_empty()),
            }
        }
        AppRef::Message { id, .. } => {
            let page = data
                .and_then(|d| d.get("messages")?.as_array())
                .and_then(|all| all.iter().find(|m| text(m, "id") == Some(id)))
                .filter(|m| text(m, "type") == Some("plain"))
                .and_then(|m| m.get("payload"))
                .filter(|p| p.get("redacted").and_then(Value::as_bool) != Some(true))
                .and_then(|p| html(p, "format", "text"));
            Shown {
                title: page_title(page.as_deref(), "App"),
                none: (data.is_some() && page.as_deref().is_none_or(str::is_empty))
                    .then(|| "This message is not an app.".into()),
                page: page.filter(|html| !html.is_empty()),
            }
        }
    }
}

impl Pane {
    fn new(app: AppRef, session: &crate::app::Session, wake: rune::Waker) -> Self {
        let (action, input, topic) = match &app {
            AppRef::Document(id) => (
                "open_document",
                object([("id", id.as_str().into())]),
                format!("document:{id}"),
            ),
            AppRef::Task(id) => (
                "search_tasks",
                object([("ids", Value::Array([id.as_str().into()].into()))]),
                format!("task:{id}"),
            ),
            AppRef::Message { thread, .. } => (
                "open_thread",
                object([("id", thread.as_str().into())]),
                format!("thread:{thread}"),
            ),
        };
        Self {
            app,
            owner: (session.link.workspace.clone(), session.user.clone()),
            load: Load::new(&session.link, action, input.to_string(), &[&topic], wake),
            tried: false,
            #[cfg(target_os = "macos")]
            frame: None,
        }
    }

    fn problem(&self) -> Option<&str> {
        self.load.reason().filter(|why| !why.is_empty())
    }

    pub(crate) fn topics(&self) -> &[String] {
        self.load.topics()
    }

    pub(crate) fn changed(&mut self, topic: &str) {
        self.load.changed(topic);
    }

    pub(crate) fn reload(&mut self) {
        self.load.reload();
    }

    #[cfg(test)]
    pub(crate) fn page(&self) -> Option<&str> {
        #[cfg(target_os = "macos")]
        {
            Some(&self.frame.as_ref()?.html)
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn title(&self) -> String {
        shown(&self.app, self.load.data()).title
    }

    /// Runs the page the answer names. The same page keeps running; a changed one starts over.
    #[cfg(target_os = "macos")]
    fn run(&mut self) {
        let page = match self.problem() {
            Some(_) => None,
            None => shown(&self.app, self.load.data()).page,
        };
        if self.frame.as_ref().map(|f| &f.html) != page.as_ref() {
            // The old web view goes before the new one comes.
            self.frame = None;
            self.frame = page.map(Frame::new);
        }
    }
}

impl State {
    /// Opens an app beside whatever is on screen, keeping the rest of the address.
    pub(crate) fn open_app(&mut self, app: AppRef, tx: &mut Tx) {
        let current = self.navigation.places.history.current();
        if current.app.as_ref() == Some(&app) && !self.overlaid() {
            return;
        }
        let page = current.page.clone();
        self.go(
            Route {
                page,
                app: Some(app),
            },
            tx,
        );
    }

    fn close_app(&mut self, tx: &mut Tx) {
        let page = self.navigation.places.history.current().page.clone();
        self.go(page.into(), tx);
    }

    /// Makes the pane the one the address names, and takes in what it has read.
    pub(crate) fn poll_pane(&mut self) -> bool {
        let session = self.status.as_ref().ok().filter(|s| !s.user.is_empty());
        let wanted = session.and_then(|session| {
            let app = self.navigation.places.history.current().app.as_ref()?;
            Some((session, app))
        });
        let Some((session, app)) = wanted else {
            return self.pane.take().is_some();
        };
        let mut changed = false;
        if !self.pane.as_ref().is_some_and(|p| {
            p.app == *app && p.owner.0 == session.link.workspace && p.owner.1 == session.user
        }) {
            let wake = self
                .wake
                .clone()
                .unwrap_or_else(|| std::sync::Arc::new(|| {}));
            self.pane = None;
            self.pane = Some(Pane::new(app.clone(), session, wake));
            changed = true;
        }
        let Some(pane) = &mut self.pane else {
            return changed;
        };
        pane.load.reconnect(&session.link);
        if pane.load.poll() {
            if pane.problem().is_none() {
                pane.tried = false;
            }
            #[cfg(target_os = "macos")]
            pane.run();
            changed = true;
        }
        changed
    }
}

/// The third column, while there is a pane.
pub fn view(state: &State) -> Option<El> {
    let pane = state.pane.as_ref()?;
    let held = shown(&pane.app, pane.load.data());
    let mut actions = Vec::new();
    if let AppRef::Document(id) = &pane.app {
        let id = id.clone();
        actions.push(
            controls::tool("app-open-page", "Open as a page", false).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.go(Route::document(id.clone()), tx);
                },
            ),
        );
    }
    actions.push(controls::tool("app-close", "Close", false).on_press(State::close_app));
    let body = if let Some(why) = pane.problem() {
        surfaces::failed(
            "app-failed",
            "This app",
            why,
            pane.tried,
            |s: &mut State, _| {
                if let Some(pane) = &mut s.pane {
                    pane.tried = true;
                    pane.reload();
                }
            },
        )
    } else if let Some(none) = &held.none {
        content::app_pane_none(none).key("app-none")
    } else if held.page.is_some() {
        pane_app(pane)
    } else {
        el().key("app-loading")
    };
    Some(
        col()
            .key("app-column")
            .child(content::app_pane(&held.title, actions, body)),
    )
}

/// app.css `.app-frame`: the place the web view fills. `retry` starts it over once it did not.
#[cfg(target_os = "macos")]
pub(crate) fn running(
    frame: &Frame,
    tried: bool,
    retry: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    if frame.running.is_none() && frame.slot.is_backed() {
        return surfaces::failed(
            "app-failed",
            "This app",
            crate::load::NO_REASON,
            tried,
            retry,
        );
    }
    el().key("app-frame")
        .w_full()
        .grow(1.)
        .shrink()
        .min_h(0.)
        .fill(crate::design::theme().surface)
        .native_view_under(&frame.slot)
}

/// The pane's own app.
#[cfg(target_os = "macos")]
fn pane_app(pane: &Pane) -> El {
    let Some(frame) = &pane.frame else {
        return el().key("app-loading");
    };
    running(frame, pane.tried, |s: &mut State, _| {
        if let Some(pane) = &mut s.pane {
            pane.tried = true;
            pane.frame = None;
            pane.run();
        }
    })
}

#[cfg(not(target_os = "macos"))]
fn pane_app(_: &Pane) -> El {
    content::app_pane_none("App previews require macOS.")
}

/// Rune blurs its canvas. The web view underneath needs the same glass in page coordinates.
#[cfg(target_os = "macos")]
fn glass<S: 'static>(rt: &rune::Runtime<S>, view: &rune::NativeViewDraw) -> Vec<[f32; 5]> {
    let scale = rt.input_scale();
    let (width, height) = rt.viewport();
    rt.backdrop_filters()
        .iter()
        .map(|b| &rt.instances()[b.instance as usize])
        .filter(|paint| {
            // Rune clips occluders to the window and rounds painted edges to pixels.
            let [x, y, w, h] = paint.rect;
            let edges = [
                x.max(0.),
                y.max(0.),
                (x + w).min(width * scale),
                (y + h).min(height * scale),
            ];
            view.occluders.iter().any(|o| {
                let [x, y, w, h] = o.rect;
                edges
                    .into_iter()
                    .zip([x, y, x + w, y + h])
                    .all(|(a, b)| (a - b).abs() <= 1.)
            })
        })
        .map(|paint| {
            let [x, y, w, h] = paint.rect;
            [x - view.rect[0], y - view.rect[1], w, h, paint.radii[0]].map(|n| n / scale)
        })
        .collect()
}

#[cfg(target_os = "macos")]
pub(crate) fn frost(rt: &rune::Runtime<State>) {
    let s = &rt.state;
    for view in rt.native_views() {
        let areas = glass(rt, view);
        let blur = crate::design::theme().glass_blur.unwrap_or_default();
        let pane = s.pane.as_ref().and_then(|p| p.frame.as_ref());
        let doc = s.navigation.knowledge.app_frame();
        if let Some(frame) = [pane, doc]
            .into_iter()
            .flatten()
            .find(|f| f.slot.id() == view.view_id)
        {
            if let Some(page) = &frame.running {
                page.glass(areas, blur);
            }
        } else if let Some(review) = &s.navigation.review {
            review.glass(view, areas, blur);
        }
    }
}

#[cfg(test)]
#[path = "pane_tests.rs"]
mod tests;
