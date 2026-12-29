//! ReviewPart.tsx `Preview`: a page running inside the review, used or commented on.

use super::line;
use super::parts::{PREVIEW_ERROR, Shown, slots};
use crate::State;
use crate::design::{controls::tool, theme};
use crate::reader::{object, string};
use hyperidle_viewer::{Event, Page, Pointing, Preview, Rect};
use rune::raw_window_handle::HasWindowHandle;
use rune::{Cursor, Drag, El, Pixels, PointerEvent, col, el, row};
use serde_json::Value;
use std::collections::HashMap;

/// A page's height until it tells its own.
const HEIGHT: f64 = 480.;
/// How tall a page may be inside the review; More space has no limit.
const TALLEST: f64 = 600.;
const WHOLE: &str = "the page";

/// One running page of a review.
pub(super) struct Running {
    /// The id of its part.
    pub(super) part: String,
    url: String,
    /// The workspace's server, whose own pages get no origin.
    ours: String,
    /// Above `slot`, so that it goes before the place it runs in.
    view: Option<Preview>,
    slot: rune::NativeView,
    /// A `data:` page: it is pointed into. A web address is commented on whole.
    sealed: bool,
    height: f64,
    pub(super) comment: bool,
    hover: Option<Rect>,
    /// Where the elements the pins watch stand in the page.
    places: HashMap<String, Rect>,
    pub(super) watched: Vec<String>,
    size: (f64, f64),
    /// The picture of the page in a run without a window, which draws no web view.
    still: Pixels,
}

/// Something in a page was pressed: a new pin's part, spot and label.
type Click = (String, Value, String);

fn is_page(url: &str) -> bool {
    let starts = |scheme: &str| {
        url.get(..scheme.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(scheme))
    };
    starts("data:") || starts("http:") || starts("https:")
}

impl super::Open {
    pub(crate) fn glass(
        &self,
        view: &rune::NativeViewDraw,
        areas: Vec<[f32; 5]>,
        blur: (f32, f32),
    ) {
        if let Some(page) = self
            .shown
            .pages
            .values()
            .find(|p| p.slot.id() == view.view_id)
            .and_then(|p| p.view.as_ref())
        {
            page.glass(areas, blur);
        }
    }
}

impl Running {
    fn new(part: &str, url: &str, ours: &str, wake: &rune::Waker) -> Self {
        let slot = rune::NativeView::new();
        let view = slot
            .window_handle()
            .ok()
            .and_then(|host| Preview::open(host, Page::Address { url, ours }));
        if let Some(view) = &view {
            let wake = wake.clone();
            view.on_event(move || wake());
        }
        Self {
            part: part.to_owned(),
            url: url.to_owned(),
            ours: ours.to_owned(),
            view,
            slot,
            sealed: url
                .get(..5)
                .is_some_and(|s| s.eq_ignore_ascii_case("data:")),
            height: HEIGHT,
            comment: false,
            hover: None,
            places: HashMap::new(),
            watched: Vec::new(),
            size: (0., 0.),
            still: Pixels::default(),
        }
    }

    /// It was to run and does not.
    fn failed(&self) -> bool {
        self.view.is_none() && self.slot.is_backed()
    }

    fn use_it(&mut self) {
        self.comment = false;
        self.hover = None;
        if let Some(view) = &self.view {
            view.use_page(true);
        }
    }

    /// Where the element `selector` stands in the page, `[left, top, width, height]`.
    pub(super) fn place(&self, selector: &str) -> Option<[f32; 4]> {
        let r = self.places.get(selector)?;
        Some([r.left as f32, r.top as f32, r.width as f32, r.height as f32])
    }

    /// Takes in what the page said; a press comes back.
    fn heard(&mut self, event: Event) -> Option<Click> {
        match event {
            Event::Height(height) => self.height = height,
            Event::Places(places) => self.places = places,
            Event::Point(Pointing::Hover, pointed) => self.hover = Some(pointed.rect),
            Event::Point(Pointing::Click, pointed) => {
                let spot = object([
                    ("kind", "element".into()),
                    ("selector", pointed.selector.as_str().into()),
                ]);
                return Some((self.part.clone(), spot, pointed.label()));
            }
        }
        None
    }

    /// The element whose places the pins need. The page is only asked when they change.
    pub(super) fn watch(&mut self, selectors: Vec<String>) {
        if self.watched != selectors {
            self.watched = selectors;
            if let Some(view) = &self.view {
                view.watch(&self.watched);
            }
        }
    }
}

impl Shown {
    /// Runs the pages of `parts`, or only the one of `wide`. A page already running at the same
    /// address keeps running.
    pub(super) fn run_pages(&mut self, parts: &[Value], wide: Option<&str>, ours: &str) {
        let wanted: Vec<_> = slots(parts)
            .filter(|(slot, part)| {
                wide.is_none_or(|wide| wide == slot)
                    && string(part, "kind") == Some("preview")
                    && string(part, "url").is_some_and(is_page)
            })
            .collect();
        self.pages.retain(|slot, running| {
            wanted
                .iter()
                .any(|(of, part)| of == slot && string(part, "url") == Some(&running.url))
        });
        for (slot, part) in wanted {
            self.pages.entry(slot).or_insert_with(|| {
                let id = string(part, "id").unwrap_or_default();
                let url = string(part, "url").unwrap_or_default();
                Running::new(id, url, ours, &self.wake)
            });
        }
    }

    /// Every page ends. The next run starts them afresh.
    pub(super) fn stop_pages(&mut self) {
        self.pages.clear();
    }

    /// app.css `.preview-frame`: the bar, and the page under it as tall as it says it is.
    pub(super) fn page(&self, slot: &str, wide: bool) -> Vec<El> {
        let t = theme();
        let Some(running) = self.pages.get(slot) else {
            return Vec::new();
        };
        let height = if wide {
            running.height
        } else {
            running.height.min(TALLEST)
        } as f32;
        let mode = |key: String, label: &str, comment: bool| {
            let of = slot.to_owned();
            tool(key, label, running.comment == comment)
                .on_press(move |s: &mut State| s.page_mode(&of, comment))
        };
        let bar = row()
            .key(format!("preview-bar-{slot}"))
            .w_full()
            .items_center()
            .justify_end()
            .gap(t.sp_1)
            .px(t.sp_3)
            .py(t.sp_2)
            .border_sides([0., 0., t.line_w, 0.], t.line)
            .border_layout()
            .child(mode(format!("preview-use-{slot}"), "Use it", false))
            .child(mode(format!("preview-comment-{slot}"), "Comment", true));

        let mut view = el()
            .key(format!("preview-view-{slot}"))
            .role("group")
            .label("Live preview")
            .w_full()
            .h(height)
            .fill(t.surface);
        view = if running.failed() {
            view.child(line(PREVIEW_ERROR, t.t_meta, t.ink_3))
        } else if rune::is_headless() {
            view.pixels(&running.still)
        } else {
            view.native_view_under(&running.slot)
        };
        let laid = slot.to_owned();
        let mut page = col()
            .key(page_key(slot))
            .w_full()
            .h(height)
            .on_layout_tx(move |s: &mut State, [_, _, width, height]: [f32; 4], _| {
                s.page_laid(&laid, width, height)
            })
            .child(view);
        if running.comment {
            page = page.child(pick(slot, running.sealed).h(height));
        }
        if running.comment
            && let Some(r) = running.hover
        {
            page = page.child(
                el().key(format!("preview-hover-{slot}"))
                    .absolute(r.left as f32, r.top as f32)
                    .size(r.width as f32, r.height as f32)
                    .radius(t.r_sm)
                    .outline(2. * t.line_w, t.line_w, t.accent) // app.css .pin-pick-hi
                    .inert(),
            );
        }
        vec![bar, page]
    }
}

pub(super) fn page_key(slot: &str) -> String {
    format!("review-page-{slot}")
}

/// app.css `.pin-pick`: laid over the page to point at it.
fn pick(slot: &str, sealed: bool) -> El {
    let key = format!("preview-pick-{slot}");
    let pick = el()
        .key(key)
        .role("button")
        .label("Point at something on the page")
        .focusable(true)
        .absolute(0., 0.)
        .w_full()
        .cursor(Cursor::Crosshair)
        // main.rs hears Escape only while something has the focus.
        .on_escape(|s: &mut State, _| s.use_pages());
    let (over, out, of) = (slot.to_owned(), slot.to_owned(), slot.to_owned());
    let pick = pick.on_hover_change(move |s: &mut State, inside, _| {
        if !inside {
            s.page_left(&out);
        }
    });
    if sealed {
        pick.on_pointer_move_local(move |s: &mut State, at: PointerEvent, _| {
            s.page_point(&over, Pointing::Hover, at.x, at.y)
        })
        .on_drag(move |s: &mut State, drag: &mut Drag, _| {
            let inside = drag.x >= 0. && drag.y >= 0. && drag.x <= drag.w && drag.y <= drag.h;
            if drag.phase == rune::Phase::Up && inside && !drag.cancelled() {
                s.page_point(&of, Pointing::Click, drag.x, drag.y)
            }
        })
    } else {
        pick.press_on_return()
            .on_press(move |s: &mut State| s.page_whole(&of))
    }
}

impl State {
    /// Takes in what the running pages said.
    pub(super) fn poll_pages(&mut self) -> bool {
        let Some(open) = self.navigation.review.as_deref() else {
            return false;
        };
        let said: Vec<_> = open
            .shown
            .pages
            .iter()
            .filter_map(|(slot, r)| Some((slot.clone(), r.view.as_ref()?.drain())))
            .flat_map(|(slot, events)| events.into_iter().map(move |e| (slot.clone(), e)))
            .collect();
        let changed = !said.is_empty();
        for (slot, event) in said {
            self.page_heard(&slot, event);
        }
        changed
    }

    /// Takes in one thing a page said.
    pub(super) fn page_heard(&mut self, slot: &str, event: Event) {
        let click = self.running(slot).and_then(|r| r.heard(event));
        if let Some((part, spot, label)) = click {
            self.point_at(&part, Some(spot), label);
        }
    }

    fn running(&mut self, slot: &str) -> Option<&mut Running> {
        self.navigation
            .review
            .as_deref_mut()?
            .shown
            .pages
            .get_mut(slot)
    }

    /// `Use it` or `Comment`.
    fn page_mode(&mut self, slot: &str, comment: bool) {
        let Some(running) = self.running(slot) else {
            return;
        };
        if comment {
            running.comment = true;
            if let Some(view) = &running.view {
                view.use_page(false);
            }
        } else {
            running.use_it();
        }
    }

    /// Escape always returns every page to `Use it`.
    pub(crate) fn use_pages(&mut self) {
        if let Some(open) = self.navigation.review.as_deref_mut() {
            open.shown
                .pages
                .values_mut()
                .filter(|p| p.comment)
                .for_each(Running::use_it);
        }
    }

    fn page_left(&mut self, slot: &str) {
        if let Some(running) = self.running(slot) {
            running.hover = None;
        }
    }

    fn page_point(&mut self, slot: &str, kind: Pointing, x: f32, y: f32) {
        if let Some(view) = self.running(slot).and_then(|r| r.view.as_ref()) {
            view.point(kind, f64::from(x), f64::from(y));
        }
    }

    /// A press on a web address is on the whole page.
    fn page_whole(&mut self, slot: &str) {
        if let Some(part) = self.running(slot).map(|r| r.part.clone()) {
            self.point_at(&part, None, WHOLE.into());
        }
    }

    /// The box of a page is laid out: the page takes its size, also while it is out of sight.
    fn page_laid(&mut self, slot: &str, width: f32, height: f32) {
        let zoom = crate::menus::factor();
        let Some(running) = self.running(slot) else {
            return;
        };
        let size = (f64::from(width) * zoom, f64::from(height) * zoom);
        if running.size == size || width <= 0. {
            return;
        }
        running.size = size;
        if let Some(view) = &running.view {
            view.size(size.0, size.1);
        }
        // Pictures are taken without a window, where no web view is drawn or runs by itself.
        if rune::is_headless() {
            picture(running, size);
        }
    }
}

/// Draws the page's picture where the web view would be, and lets the page run long enough to
/// tell its height and places.
fn picture(running: &Running, size: (f64, f64)) {
    let pixels = running.still.clone();
    let done = move |picture: Option<hyperidle_viewer::Picture>| {
        if let Some(p) = picture {
            pixels.set(p.width, p.height, p.rgba);
        }
    };
    if running.sealed {
        if let Some(html) = crate::inline_page::page("preview", &running.url) {
            hyperidle_viewer::still(html, size, size.1, done);
        }
    } else {
        hyperidle_viewer::still_address(
            running.url.clone(),
            running.ours.clone(),
            size,
            size.1,
            done,
        );
    }
    hyperidle_viewer::finish_stills();
}
