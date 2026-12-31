//! A review's page inside the app, as ReviewPart.tsx shows it: a live website, or a sealed page a
//! person can point at. The app draws the bar, the hover box and the pins; this says where.

use crate::mac::{Delegate, Web, follow_zoom, host_view, live, sealed, teardown_web};
use core::cell::RefCell;
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, rc::Retained,
    rc::autoreleasepool, runtime::AnyObject, runtime::ProtocolObject,
};
use objc2_app_kit::{NSAutoresizingMaskOptions, NSView};
use objc2_foundation::{
    NSData, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString, NSURL,
};
use objc2_web_kit::{
    WKContentWorld, WKFrameInfo, WKScriptMessage, WKScriptMessageHandler, WKUserContentController,
    WKWebView,
};
use raw_window_handle::WindowHandle;
use serde_json::Value;
use std::collections::HashMap;
use std::rc::Rc;

/// What a [`Preview`] shows.
pub enum Page<'a> {
    /// A whole page, run sealed: no network, no storage, no way out.
    Html(&'a str),
    /// A review's `url`: a `data:` page runs sealed, an http(s) page runs as its own site.
    /// `ours` is the workspace's server; its pages get no origin, so they cannot act as the person.
    Address { url: &'a str, ours: &'a str },
}

/// A box in the page's own view, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub top: f64,
    pub left: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pointing {
    Hover,
    Click,
}

/// The element at a spot. Every field is what the page says: data, never to be trusted.
#[derive(Clone, Debug, PartialEq)]
pub struct Pointed {
    pub selector: String,
    pub words: String,
    pub element: String,
    pub rect: Rect,
}

impl Pointed {
    /// The words of a pin on this element: `“words…”`, or `the <tag>` when it has none.
    pub fn label(&self) -> String {
        let space = |c: char| (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}';
        let words: Vec<&str> = self.words.split(space).filter(|w| !w.is_empty()).collect();
        if words.is_empty() {
            return format!("the {}", self.element);
        }
        let text: Vec<u16> = words.join(" ").encode_utf16().collect();
        if text.len() > 40 {
            format!("“{}…”", String::from_utf16_lossy(&text[..39]))
        } else {
            format!("“{}”", String::from_utf16_lossy(&text))
        }
    }
}

/// News from a sealed page. Only the latest of each kind waits to be read.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// How tall the page is, at least 120.
    Height(f64),
    /// Where the watched elements that exist are now, by selector.
    Places(HashMap<String, Rect>),
    /// The answer to [`Preview::point`].
    Point(Pointing, Pointed),
}

impl Event {
    fn replaces(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Point(a, _), Self::Point(b, _)) => a == b,
            _ => core::mem::discriminant(self) == core::mem::discriminant(other),
        }
    }
}

enum Told {
    Ready,
    News(Event),
}

fn within(text: &str, max: usize) -> bool {
    text.encode_utf16().count() <= max
}

// Rune lays out in f32. A finite JSON number can still overflow on the way there.
fn pixels(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| (*n as f32).is_finite())
}

fn rect(v: &Value) -> Option<Rect> {
    let n = |key| pixels(v.get(key)?);
    Some(Rect {
        top: n("top")?,
        left: n("left")?,
        width: n("width")?,
        height: n("height")?,
    })
}

/// What the page said, within the limits of the old `readTold`, or nothing.
fn read(message: &str) -> Option<Told> {
    let m: Value = serde_json::from_str(message).ok()?;
    let text = |key, max| m.get(key)?.as_str().filter(|s| within(s, max));
    Some(match m.get("told")?.as_str()? {
        "ready" => Told::Ready,
        "size" => Told::News(Event::Height(pixels(m.get("height")?)?.max(120.))),
        "where" => Told::News(Event::Places(
            m.get("at")?
                .as_object()?
                .iter()
                .filter(|(selector, _)| within(selector, 2000))
                .filter_map(|(selector, v)| Some((selector.clone(), rect(v)?)))
                .collect(),
        )),
        "point" => {
            let pointed = Pointed {
                selector: text("selector", 2000)?.into(),
                words: text("words", 200)?.into(),
                element: text("element", 40)?.into(),
                rect: rect(m.get("box")?)?,
            };
            match m.get("for")?.as_str()? {
                "hover" => Told::News(Event::Point(Pointing::Hover, pointed)),
                "click" => Told::News(Event::Point(Pointing::Click, pointed)),
                _ => return None,
            }
        }
        _ => return None,
    })
}

#[derive(Default)]
pub(crate) struct Ears {
    events: RefCell<Vec<Event>>,
    wake: RefCell<Option<Rc<dyn Fn()>>>,
    /// The sealed page's own frame, once its script runs.
    frame: RefCell<Option<Retained<WKFrameInfo>>>,
    watching: RefCell<Vec<String>>,
}

define_class!(
    /// Hears the script in a sealed page's frame; the page itself cannot call it.
    // SAFETY: NSObject has no subclassing requirements and Heard has no Drop impl.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = Ears]
    pub(crate) struct Heard;

    unsafe impl NSObjectProtocol for Heard {}

    unsafe impl WKScriptMessageHandler for Heard {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn received(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: main-thread WebKit hands over a live message.
            let (body, frame, web) =
                unsafe { (message.body(), message.frameInfo(), message.webView()) };
            let Ok(body) = body.downcast::<NSString>() else {
                return;
            };
            match read(&body.to_string()) {
                Some(Told::Ready) => {
                    self.ivars().frame.replace(Some(frame));
                    if let Some(web) = web {
                        self.watch(&web);
                    }
                }
                Some(Told::News(event)) => self.hear(event),
                None => {}
            }
        }
    }
);

impl Heard {
    pub(crate) fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = mtm.alloc::<Self>().set_ivars(Ears::default());
        // SAFETY: NSObject init on the main thread.
        unsafe { msg_send![super(this), init] }
    }

    /// Lets the scripts of the hidden world reach this.
    pub(crate) fn listen(&self, controller: &WKUserContentController) {
        // SAFETY: main-thread WebKit; the controller retains the handler.
        unsafe {
            controller.addScriptMessageHandler_contentWorld_name(
                ProtocolObject::from_ref(self),
                &world(self.mtm()),
                &NSString::from_str("pin"),
            );
        }
    }

    fn hear(&self, event: Event) {
        let first = {
            let mut events = self.ivars().events.borrow_mut();
            let first = events.is_empty();
            events.retain(|e| !event.replaces(e));
            events.push(event);
            first
        };
        let wake = self.ivars().wake.borrow().clone();
        if let (true, Some(wake)) = (first, wake) {
            wake();
        }
    }

    fn run(&self, web: &WKWebView, script: &str) {
        let Some(frame) = self.ivars().frame.borrow().clone() else {
            return;
        };
        // SAFETY: main-thread WebKit with a frame it handed out.
        unsafe {
            let _: () = msg_send![
                web,
                evaluateJavaScript: &*NSString::from_str(script),
                inFrame: &*frame,
                inContentWorld: &*world(self.mtm()),
                completionHandler: core::ptr::null::<AnyObject>(),
            ];
        }
    }

    fn watch(&self, web: &WKWebView) {
        // The borrow ends here: the script's answer may come in while it runs.
        let selectors = serde_json::to_string(&*self.ivars().watching.borrow())
            .expect("strings are always JSON");
        self.run(web, &format!("pin.watch({selectors})"));
    }
}

pub(crate) fn world(mtm: MainThreadMarker) -> Retained<WKContentWorld> {
    // SAFETY: main thread.
    unsafe { WKContentWorld::worldWithName(&NSString::from_str("hyperidle"), mtm) }
}

/// The page a `data:` address holds, read as `fetch(url).text()` reads it.
fn inline(url: &str) -> Option<String> {
    let url = NSURL::URLWithString(&NSString::from_str(url))?;
    let bytes = NSData::dataWithContentsOfURL(&url)?.to_vec();
    let text = String::from_utf8_lossy(&bytes);
    Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
}

pub(crate) fn scheme_is(url: &str, scheme: &str) -> bool {
    url.get(..scheme.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
}

/// A review's page running inside another view, which sizes it. Dropping it ends the page.
pub struct Preview {
    pub(crate) web: Retained<Web>,
    pub(crate) heard: Option<Retained<Heard>>,
    delegate: Retained<Delegate>,
}

impl Preview {
    /// Frost the parts of the page covered by glass, in CSS pixels.
    pub fn glass(&self, areas: Vec<[f32; 5]>, blur: (f32, f32)) {
        self.delegate.glass(&self.web, areas, blur);
    }

    /// Puts the page inside the AppKit view behind `host`, filling it. `None` off the main thread,
    /// for any other kind of handle, for an address that is neither `data:` nor http(s), or when
    /// the view cannot be made.
    pub fn open(host: WindowHandle<'_>, page: Page<'_>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let host: &NSView = host_view(&host)?;
        autoreleasepool(|_| {
            let (web, delegate, heard) = match page {
                Page::Html(html) => Self::sealed(mtm, host, html)?,
                Page::Address { url, .. } if scheme_is(url, "data:") => {
                    Self::sealed(mtm, host, &inline(url)?)?
                }
                Page::Address { url, ours } => {
                    let (web, delegate) = live(mtm, host.bounds(), url, ours, true)?;
                    (web, delegate, None)
                }
            };
            web.setAutoresizingMask(
                NSAutoresizingMaskOptions::ViewWidthSizable
                    | NSAutoresizingMaskOptions::ViewHeightSizable,
            );
            follow_zoom(&web);
            host.addSubview(&web);
            Some(Self {
                web,
                heard,
                delegate,
            })
        })
    }

    fn sealed(
        mtm: MainThreadMarker,
        host: &NSView,
        html: &str,
    ) -> Option<(Retained<Web>, Retained<Delegate>, Option<Retained<Heard>>)> {
        let heard = Heard::new(mtm);
        let (web, delegate) = sealed(mtm, host.bounds(), html, Some(&heard))?;
        Some((web, delegate, Some(heard)))
    }

    /// Lays the page out in a box of this size, also before the view around it is drawn: a page
    /// far out of sight still tells how tall it is at its width.
    pub fn size(&self, width: f64, height: f64) {
        self.web
            .setFrame(NSRect::new(NSPoint::ZERO, NSSize::new(width, height)));
    }

    /// Calls `wake` on the main thread when there is news to [`drain`](Self::drain), and at once if
    /// some already waits.
    pub fn on_event(&self, wake: impl Fn() + 'static) {
        let Some(heard) = &self.heard else {
            return;
        };
        let wake: Rc<dyn Fn()> = Rc::new(wake);
        let ears = heard.ivars();
        ears.wake.replace(Some(wake.clone()));
        let waiting = !ears.events.borrow().is_empty();
        if waiting {
            wake();
        }
    }

    pub fn drain(&self) -> Vec<Event> {
        self.heard
            .as_ref()
            .map_or_else(Vec::new, |heard| heard.ivars().events.take())
    }

    /// Whether the mouse and keys reach the page ("Use it"), or pass it by ("Comment").
    pub fn use_page(&self, on: bool) {
        self.web.set_deaf(!on);
    }

    /// Asks what is at `x`,`y` of the view. A live page does not answer: a comment on it is on the
    /// whole page.
    pub fn point(&self, kind: Pointing, x: f64, y: f64) {
        if let Some(heard) = &self.heard
            && x.is_finite()
            && y.is_finite()
        {
            let how = match kind {
                Pointing::Hover => "hover",
                Pointing::Click => "click",
            };
            heard.run(&self.web, &format!("pin.at({x},{y},\"{how}\")"));
        }
    }

    /// The elements whose places the pins need. Told now, and again when the page moves them.
    pub fn watch(&self, selectors: &[String]) {
        if let Some(heard) = &self.heard {
            heard.ivars().watching.replace(selectors.to_vec());
            heard.watch(&self.web);
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        if let Some(heard) = &self.heard {
            let ears = heard.ivars();
            ears.wake.replace(None);
            ears.frame.replace(None);
        }
        autoreleasepool(|_| {
            teardown_web(&self.web);
            self.web.removeFromSuperview();
        });
    }
}

#[cfg(test)]
pub(crate) fn verify() {
    let pointed = |words: &str| {
        Pointed {
            selector: "p".into(),
            words: words.into(),
            element: "p".into(),
            rect: Rect {
                top: 0.,
                left: 0.,
                width: 0.,
                height: 0.,
            },
        }
        .label()
    };
    assert_eq!(pointed(" \n\t\u{a0}\u{feff} "), "the p");
    assert_eq!(pointed("  Add\n\n a\tseat "), "“Add a seat”");
    assert_eq!(pointed(&"a".repeat(40)), format!("“{}”", "a".repeat(40)));
    assert_eq!(pointed(&"a".repeat(41)), format!("“{}…”", "a".repeat(39)));
    // Forty is counted as JavaScript counts: an emoji is two, and a half one shows as broken.
    assert_eq!(pointed(&"😀".repeat(20)), format!("“{}”", "😀".repeat(20)));
    assert_eq!(
        pointed(&"😀".repeat(21)),
        format!("“{}\u{fffd}…”", "😀".repeat(19))
    );

    let at = r#""box":{"top":1,"left":2,"width":3,"height":4}"#;
    let point = |selector: &str, words: &str, element: &str, how: &str| {
        format!(
            r#"{{"told":"point","for":"{how}","selector":"{selector}","words":"{words}","element":"{element}",{at}}}"#
        )
    };
    let long = |n| "x".repeat(n);
    assert!(read(&point(&long(2000), &long(200), &long(40), "click")).is_some());
    for bad in [
        "not json".to_owned(),
        r#"{"told":"size","height":"9"}"#.into(),
        r#"{"told":"size","height":1e999}"#.into(),
        r#"{"told":"size","height":1e300}"#.into(),
        r#"{"told":"nothing"}"#.into(),
        point(&long(2001), "w", "p", "click"),
        point("p", &long(201), "p", "click"),
        point("p", "w", &long(41), "hover"),
        point("p", "w", "p", "press"),
        point("p", "w", "p", "hover").replace("\"top\":1", "\"top\":null"),
    ] {
        assert!(read(&bad).is_none(), "expected reject for {bad}");
    }
    let places = format!(
        r#"{{"told":"where","at":{{"a":{{"top":1,"left":2,"width":3,"height":4}},"b":{{"top":1}},"{}":{{"top":1,"left":2,"width":3,"height":4}}}}}}"#,
        long(2001)
    );
    let Some(Told::News(Event::Places(at))) = read(&places) else {
        panic!("places");
    };
    assert_eq!(at.keys().collect::<Vec<_>>(), ["a"]);
    assert!(matches!(
        read(r#"{"told":"size","height":3}"#),
        Some(Told::News(Event::Height(120.)))
    ));
}
