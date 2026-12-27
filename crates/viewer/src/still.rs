//! One picture of a page, taken in a web view and then thrown away. A list shows the
//! picture: it scrolls, is clipped and costs like any image, where a running page would not.
use crate::mac::{Delegate, GlobalBlockDescriptor, Web, live, sealed, teardown_web};
use core::cell::{Cell, RefCell};
use core::ffi::c_void;
use objc2::{
    ClassType, Encoding, MainThreadMarker, MainThreadOnly, RefEncode, msg_send, rc::Retained,
    runtime::AnyObject, sel,
};
use objc2_app_kit::{NSBackingStoreType, NSImage, NSWindow, NSWindowStyleMask};
use objc2_foundation::{NSDate, NSObject, NSPoint, NSRect, NSRunLoop, NSSize};
use objc2_web_kit::{WKSnapshotConfiguration, WKWebView};
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// How many seconds a page may take before the next one gets its turn.
const TIMEOUT: f64 = 5.0;
/// A live page may take this long to load before it is pictured as far as it got.
const LOADING: f64 = 8.0;
/// Given to a live page after it loaded, for what its scripts still draw.
const SETTLE: f64 = 1.0;
/// Given to a sealed page after it loaded, so an immediate leave blanks it before the picture.
const SEALED_SETTLE: f64 = 0.15;

/// Straight-from-the-screen pixels, RGBA and opaque.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

enum Source {
    Sealed(String),
    Live { url: String, ours: String },
}

struct Job {
    source: Source,
    /// The page's window, in points.
    size: (f64, f64),
    /// How much of its top is pictured.
    top: f64,
    done: Box<dyn FnOnce(Option<Picture>)>,
}

struct Current {
    id: u64,
    web: Retained<Web>,
    delegate: Retained<Delegate>,
    window: Retained<NSWindow>,
    size: (f64, f64),
    top: f64,
    live: bool,
    loaded: bool,
    asked: bool,
    done: Box<dyn FnOnce(Option<Picture>)>,
}

thread_local! {
    static NEXT_ID: Cell<u64> = const { Cell::new(1) };
    static QUEUE: RefCell<VecDeque<Job>> = const { RefCell::new(VecDeque::new()) };
    static CURRENT: RefCell<Option<Current>> = const { RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn current_for_test() -> Option<(Retained<Web>, Retained<Delegate>)> {
    CURRENT.with(|current| {
        current
            .borrow()
            .as_ref()
            .map(|c| (c.web.clone(), c.delegate.clone()))
    })
}

/// Pictures the `top` points of the sealed page `html` in a window of `size`, at two pixels a
/// point. One page runs at a time; `done` hears of it on the main thread, with `None` if it cannot
/// be made.
pub fn still(
    html: String,
    size: (f64, f64),
    top: f64,
    done: impl FnOnce(Option<Picture>) + 'static,
) {
    ask(Source::Sealed(html), size, top, Box::new(done));
}

/// The same for a live http(s) page, run as the old app's review card ran it: scripts only, no
/// origin, no forms. `ours` is the workspace's server. A page still loading after eight seconds is
/// pictured as far as it got.
pub fn still_address(
    url: String,
    ours: String,
    size: (f64, f64),
    top: f64,
    done: impl FnOnce(Option<Picture>) + 'static,
) {
    ask(Source::Live { url, ours }, size, top, Box::new(done));
}

fn ask(source: Source, size: (f64, f64), top: f64, done: Box<dyn FnOnce(Option<Picture>)>) {
    QUEUE.with(|queue| {
        queue.borrow_mut().push_back(Job {
            source,
            size,
            top,
            done,
        })
    });
    next();
}

/// Runs the main run loop until the pictures asked for are made, or fifteen seconds. Only for a run
/// without a window, where nothing else runs it; an app has no reason to wait.
pub fn finish_stills() {
    let until = Instant::now() + Duration::from_secs(15);
    while CURRENT.with(|current| current.borrow().is_some()) && Instant::now() < until {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
    }
}

fn next() {
    while CURRENT.with(|current| current.borrow().is_none()) {
        let Some(job) = QUEUE.with(|queue| queue.borrow_mut().pop_front()) else {
            return;
        };
        let Some(mtm) = MainThreadMarker::new() else {
            (job.done)(None);
            continue;
        };
        let rect = NSRect::new(NSPoint::ZERO, NSSize::new(job.size.0, job.size.1));
        let made = match &job.source {
            Source::Sealed(html) => sealed(mtm, rect, html, None, false),
            Source::Live { url, ours } => live(mtm, rect, url, ours, false),
        };
        let Some((web, delegate)) = made else {
            (job.done)(None);
            continue;
        };
        let live = matches!(job.source, Source::Live { .. });
        // SAFETY: main-thread AppKit; the window is never shown and lives as long as its view.
        let window = unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window.setContentView(Some(&web));
            window
        };
        ring_after(&delegate, if live { LOADING } else { TIMEOUT });
        let id = NEXT_ID.with(|next| {
            let id = next.get();
            next.set(id + 1);
            id
        });
        CURRENT.with(|current| {
            *current.borrow_mut() = Some(Current {
                id,
                web,
                delegate,
                window,
                size: job.size,
                top: job.top,
                live,
                loaded: false,
                asked: false,
                done: job.done,
            })
        });
    }
}

/// The one clock of the page being pictured.
fn ring_after(delegate: &Delegate, seconds: f64) {
    // SAFETY: this delegate's own delayed message, on the main thread.
    unsafe {
        let _: () = msg_send![
            delegate,
            performSelector: sel!(stillTimedOut:),
            withObject: core::ptr::null::<AnyObject>(),
            afterDelay: seconds,
        ];
    }
}

fn stop_clock(delegate: &Delegate) {
    // SAFETY: takes back this delegate's own delayed message, on the main thread.
    unsafe {
        let _: () = msg_send![
            NSObject::class(),
            cancelPreviousPerformRequestsWithTarget: delegate,
            selector: sel!(stillTimedOut:),
            object: core::ptr::null::<AnyObject>(),
        ];
    }
}

fn finish(current: Current, picture: Option<Picture>) {
    stop_clock(&current.delegate);
    teardown_web(&current.web);
    current.window.setContentView(None);
    current.window.close();
    (current.done)(picture);
    next();
}

/// A view finished loading: if it is the one being pictured, take the picture after it settles.
pub(crate) fn loaded(web: &WKWebView) {
    CURRENT.with(|current| {
        let mut current = current.borrow_mut();
        let Some(current) = current.as_mut() else {
            return;
        };
        let ours = !current.loaded && core::ptr::eq::<WKWebView>(&**current.web, web);
        current.loaded |= ours;
        if ours && !current.asked {
            stop_clock(&current.delegate);
            ring_after(
                &current.delegate,
                if current.live { SETTLE } else { SEALED_SETTLE },
            );
        }
    });
}

fn take() {
    let wanted = CURRENT.with(|current| {
        let mut current = current.borrow_mut();
        let current = current.as_mut().filter(|c| !c.asked)?;
        current.asked = true;
        stop_clock(&current.delegate);
        ring_after(&current.delegate, TIMEOUT);
        Some((current.id, current.web.clone(), current.size.0, current.top))
    });
    let (Some((id, web, width, top)), Some(mtm)) = (wanted, MainThreadMarker::new()) else {
        return;
    };
    let block = TakenBlock {
        // SAFETY: stack block copied by WebKit; `id` is POD so no copy/dispose helper is needed.
        isa: core::ptr::addr_of!(_NSConcreteStackBlock),
        flags: 0,
        reserved: 0,
        invoke: taken,
        descriptor: core::ptr::addr_of!(DESCRIPTOR),
        id,
    };
    // SAFETY: main-thread WebKit; WebKit copies the stack block and invokes it once.
    unsafe {
        let config = WKSnapshotConfiguration::new(mtm);
        config.setRect(NSRect::new(NSPoint::ZERO, NSSize::new(width, top)));
        let _: () = msg_send![
            &*web,
            takeSnapshotWithConfiguration: &*config,
            completionHandler: core::ptr::addr_of!(block) as *const AnyObject,
        ];
    }
}

/// Ends the current job if it is the one meant.
fn end(is: impl Fn(&Current) -> bool, picture: impl FnOnce(&Current) -> Option<Picture>) {
    let current = CURRENT.with(|current| current.borrow_mut().take_if(|c| is(c)));
    if let Some(current) = current {
        let picture = picture(&current);
        finish(current, picture);
    }
}

/// A sealed view did not load, or its process is gone.
pub(crate) fn failed(web: &WKWebView) {
    end(|c| core::ptr::eq::<WKWebView>(&**c.web, web), |_| None);
}

/// The clock rang: a loaded page (or a live page still loading) is pictured now; anything else
/// took too long.
pub(crate) fn timed_out(delegate: &Delegate) {
    let pending = CURRENT.with(|current| {
        current.borrow().as_ref().is_some_and(|c| {
            core::ptr::eq(&*c.delegate, delegate) && (c.live || c.loaded) && !c.asked
        })
    });
    if pending {
        take();
    } else {
        end(|c| core::ptr::eq(&*c.delegate, delegate), |_| None);
    }
}

#[repr(C)]
struct TakenBlock {
    isa: *const c_void,
    flags: i32,
    reserved: i32,
    invoke: unsafe extern "C" fn(*mut TakenBlock, *mut NSImage, *mut AnyObject),
    descriptor: *const GlobalBlockDescriptor,
    id: u64,
}

static DESCRIPTOR: GlobalBlockDescriptor = GlobalBlockDescriptor {
    reserved: 0,
    size: core::mem::size_of::<TakenBlock>(),
};

unsafe extern "C" {
    static _NSConcreteStackBlock: c_void;
}

unsafe extern "C" fn taken(block: *mut TakenBlock, image: *mut NSImage, _: *mut AnyObject) {
    // SAFETY: WebKit invokes the copied block on the main thread.
    let id = unsafe { (*block).id };
    // SAFETY: WebKit hands the handler a live image or nil, on the main thread.
    let image = unsafe { image.as_ref() };
    end(
        |c| c.id == id,
        |c| image.and_then(|image| pixels(image, c.size.0, c.top)),
    );
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGColorSpaceSRGB: *const c_void;
    fn CGColorSpaceCreateWithName(name: *const c_void) -> *mut c_void;
    fn CGColorSpaceRelease(space: *mut c_void);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits: usize,
        stride: usize,
        space: *mut c_void,
        info: u32,
    ) -> *mut c_void;
    fn CGContextDrawImage(context: *mut c_void, rect: NSRect, image: *const CgImage);
    fn CGContextRelease(context: *mut c_void);
}

/// The opaque type behind CGImageRef.
#[repr(C)]
struct CgImage([u8; 0]);
// SAFETY: only ever used behind the pointer AppKit hands out.
unsafe impl RefEncode for CgImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

/// The image as `2 × width` by `2 × height` pixels in sRGB.
fn pixels(image: &NSImage, width: f64, height: f64) -> Option<Picture> {
    let (w, h) = (
        (width * 2.).round() as usize,
        (height * 2.).round() as usize,
    );
    if w == 0 || h == 0 {
        return None;
    }
    let mut rgba = vec![0u8; w * h * 4];
    // SAFETY: the context draws into `rgba`, which outlives it; the image lends its CGImage for
    // the length of this call.
    unsafe {
        let drawn: *const CgImage = msg_send![
            image,
            CGImageForProposedRect: core::ptr::null_mut::<NSRect>(),
            context: core::ptr::null_mut::<AnyObject>(),
            hints: core::ptr::null_mut::<AnyObject>(),
        ];
        if drawn.is_null() {
            return None;
        }
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        // kCGImageAlphaPremultipliedLast
        let context = CGBitmapContextCreate(rgba.as_mut_ptr().cast(), w, h, 8, w * 4, space, 1);
        CGColorSpaceRelease(space);
        if context.is_null() {
            return None;
        }
        let all = NSRect::new(NSPoint::ZERO, NSSize::new(w as f64, h as f64));
        CGContextDrawImage(context, all, drawn);
        CGContextRelease(context);
    }
    Some(Picture {
        width: w as u32,
        height: h as u32,
        rgba,
    })
}
