//! Every way out of a preview, with the result measured in the old app (its window guard and its
//! own frames in Electron): nothing ever opened the browser or a window, a sealed page that left
//! its document went blank, and a live page moved inside its frame.

use super::{Server, handle, make_window, reply, spin, wait};
use crate::{Embedded, Page, Preview};
use objc2::{
    ClassType, Encoding, MainThreadMarker, RefEncode, msg_send, rc::Retained, runtime::AnyObject,
};
use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView, NSWindow};
use objc2_foundation::{NSPoint, NSString};
use objc2_web_kit::WKWebView;
use std::collections::HashMap;
use std::net::TcpListener;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Stays,
    /// A sealed page: the old frame showed nothing.
    Blank,
    /// A live page: the frame shows the other address.
    Moves,
}
use End::{Blank, Moves, Stays};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Click,
    Middle,
    Command,
    Shift,
    Option,
    Control,
    Right,
    /// The page does it itself once told `'go'`.
    Itself,
}

/// Name, what is done, and the old result for a sealed page, a live page and one of ours.
type Way = (&'static str, Act, End, End, End);

const WAYS: &[Way] = &[
    ("link", Act::Click, Blank, Moves, Moves),
    ("blank", Act::Click, Stays, Stays, Stays),
    ("top", Act::Click, Stays, Stays, Stays),
    ("parent", Act::Click, Stays, Stays, Stays),
    ("middle", Act::Middle, Stays, Stays, Stays),
    ("command", Act::Command, Stays, Stays, Stays),
    ("shift", Act::Shift, Stays, Stays, Stays),
    ("option", Act::Option, Stays, Stays, Stays),
    ("control", Act::Control, Stays, Stays, Stays),
    ("right", Act::Right, Stays, Stays, Stays),
    ("middleblank", Act::Middle, Stays, Stays, Stays),
    ("open", Act::Click, Stays, Stays, Stays),
    ("openauto", Act::Itself, Stays, Stays, Stays),
    ("form", Act::Click, Stays, Moves, Moves),
    ("formblank", Act::Click, Stays, Stays, Stays),
    ("formtop", Act::Click, Stays, Stays, Stays),
    ("loc", Act::Click, Blank, Moves, Moves),
    ("toploc", Act::Click, Stays, Stays, Stays),
    ("parentloc", Act::Click, Stays, Stays, Stays),
    ("autoloc", Act::Itself, Blank, Moves, Moves),
    ("autotop", Act::Itself, Stays, Stays, Stays),
    ("meta", Act::Itself, Blank, Moves, Moves),
    ("redirect", Act::Click, Blank, Moves, Moves),
    ("redirectblank", Act::Click, Stays, Stays, Stays),
    ("mailto", Act::Click, Blank, Stays, Stays),
    ("mailtoblank", Act::Click, Stays, Stays, Stays),
    ("mailtotop", Act::Click, Stays, Stays, Stays),
    ("custom", Act::Click, Blank, Stays, Stays),
    ("customauto", Act::Itself, Blank, Stays, Stays),
    ("jsopen", Act::Click, Stays, Stays, Stays),
    ("download", Act::Click, Blank, Moves, Moves),
    ("downloadown", Act::Click, Blank, Stays, Moves),
    ("scriptclick", Act::Itself, Blank, Moves, Moves),
    ("scriptclickblank", Act::Itself, Stays, Stays, Stays),
    ("hash", Act::Click, Blank, Stays, Stays),
    ("hashscript", Act::Click, Stays, Stays, Stays),
    ("push", Act::Click, Stays, Stays, Stays),
    ("reload", Act::Itself, Stays, Stays, Stays),
    ("prevented", Act::Click, Stays, Stays, Stays),
    ("query", Act::Click, Blank, Stays, Stays),
    ("relative", Act::Click, Blank, Moves, Moves),
    ("empty", Act::Click, Blank, Stays, Stays),
    ("commandform", Act::Command, Stays, Stays, Stays),
    ("inner", Act::Itself, Stays, Moves, Moves),
    ("hashloc", Act::Click, Blank, Stays, Stays),
    ("datalink", Act::Click, Blank, Moves, Moves),
    ("dataloc", Act::Click, Blank, Moves, Moves),
    ("aboutblank", Act::Click, Blank, Moves, Moves),
];

const GREEN: &str = "rgb(0,128,0)";

/// The page for one way out. It says `ready` once loaded, runs `Itself` actions on `'go'`, and
/// says `handled` shortly after the attempt actually completed: by a timer, as a window
/// nobody sees has no animation frames.
fn page(way: &str, act: Act, dest: &str, redirect: &str, own: &str, sealed: bool) -> String {
    let at = "style='position:fixed;left:0;top:0;width:200px;height:100px;display:block'";
    let a = |href: &str, extra: &str| format!(r#"<a {at} href="{href}" {extra}>go</a>"#);
    let button = |js: &str| format!(r#"<button {at} onclick="{js}">go</button>"#);
    let form =
        |extra: &str| format!(r#"<form action="{dest}" {extra}><button {at}>go</button></form>"#);
    let on_go = |js: &str| {
        format!(
            "<script>addEventListener('message',e=>{{if(e.data==='go'){{{js};done();}}}})</script>"
        )
    };
    let new = "target=_blank";
    let mail = "mailto:nobody@example.invalid";
    let body = match way {
        "link" | "middle" | "command" | "shift" | "option" | "control" | "right" => a(dest, ""),
        "blank" | "middleblank" => a(dest, new),
        "top" => a(dest, "target=_top"),
        "parent" => a(dest, "target=_parent"),
        "open" => button(&format!("window.open('{dest}')")),
        "openauto" => on_go(&format!("window.open('{dest}')")),
        "form" => form(""),
        "formblank" => form(new),
        "formtop" => form("target=_top"),
        "loc" => button(&format!("location.href='{dest}'")),
        "toploc" => button(&format!("top.location.href='{dest}'")),
        "parentloc" => button(&format!("parent.location.href='{dest}'")),
        "autoloc" => on_go(&format!("location.href='{dest}'")),
        "autotop" => on_go(&format!("try{{top.location.href='{dest}'}}catch{{}}")),
        "meta" => on_go(&format!(
            "document.head.insertAdjacentHTML('beforeend','<meta http-equiv=refresh content=\\'0;url={dest}\\'>')"
        )),
        "redirect" => a(redirect, ""),
        "redirectblank" => a(redirect, new),
        "mailto" => a(mail, ""),
        "mailtoblank" => a(mail, new),
        "mailtotop" => a(mail, "target=_top"),
        "custom" => a("hyperidle-test-nothing:x", ""),
        "customauto" => on_go("location.href='hyperidle-test-nothing:x'"),
        "jsopen" => a(&format!("javascript:void window.open('{dest}')"), ""),
        "download" => a(dest, "download"),
        "downloadown" => a(own, "download"),
        "scriptclick" => {
            format!("<a id=s href='{dest}'></a>") + &on_go("document.getElementById('s').click()")
        }
        "scriptclickblank" => {
            format!("<a id=s href='{dest}' {new}></a>")
                + &on_go("document.getElementById('s').click()")
        }
        "reload" => concat!(
            "<script>addEventListener('message',e=>{if(e.data==='go'){",
            "window.name='1';document.body.style.background='red';location.reload();}});",
            "addEventListener('load',()=>{if(window.name==='1')done();});</script>"
        )
        .to_owned(),
        "hash" => a("#sec", "") + "<div id=sec></div>",
        "hashscript" => button("location.hash='sec'"),
        "push" => button("history.pushState(null,'','#p')"),
        "prevented" => a(dest, "onclick='event.preventDefault()'"),
        "query" => {
            a("?x=1", "")
                + "<script>addEventListener('load',()=>{if(location.search==='?x=1')done();});</script>"
        }
        "relative" => a("page2.html", ""),
        "empty" => {
            a("", "onclick=\"window.name='1'\"")
                + "<script>addEventListener('load',()=>{if(window.name==='1')done();});</script>"
        }
        "commandform" => form(""),
        "inner" => format!(
            "<script>addEventListener('securitypolicyviolation',e=>{{if(e.effectiveDirective==='frame-src')done();}});\
             addEventListener('message',e=>{{if(e.data==='go'){{const f=document.createElement('iframe');f.src='{dest}';document.body.append(f);}}}})</script>"
        ),
        "hashloc" => button("location.href='#x'"),
        "datalink" => a("data:text/html,hi", ""),
        "dataloc" => button("location.href='data:text/html,hi'"),
        "aboutblank" => a("about:blank", ""),
        _ => unreachable!("{way}"),
    };
    let say = if sealed {
        "const say=n=>parent.parent.postMessage({width:n},'*');"
    } else {
        "const say=n=>{new Image().src='/saw/'+n+'?'+Math.random()};"
    };
    let click_hooks = if act == Act::Itself {
        ""
    } else {
        "for(const k of ['click','auxclick','contextmenu'])addEventListener(k,done,false);"
    };
    format!(
        "<style>html,body{{margin:0;height:100%;background:{GREEN}}}</style>\
         <script>{say}const done=()=>setTimeout(()=>say('handled'),40);\
         {click_hooks}\
         addEventListener('load',()=>{{if(window.name!=='1')say('ready');}});</script>{body}"
    )
}

/// Whether the view shows the page's green where its link is not.
fn green(web: &WKWebView) -> bool {
    // SAFETY: AppKit's own view-display capture on the main thread.
    unsafe {
        let bounds = web.bounds();
        let bitmap: Retained<AnyObject> =
            msg_send![web, bitmapImageRepForCachingDisplayInRect: bounds];
        let _: () = msg_send![web, cacheDisplayInRect: bounds, toBitmapImageRep: &*bitmap];
        let color: Option<Retained<AnyObject>> =
            msg_send![&*bitmap, colorAtX: 800isize, y: 600isize];
        color.is_some_and(|color| {
            let green: f64 = msg_send![&*color, greenComponent];
            let red: f64 = msg_send![&*color, redComponent];
            (0.4..0.62).contains(&green) && red < 0.3
        })
    }
}

/// A mouse press and release over the page's link, as AppKit hands them to the view under it.
fn press(window: &NSWindow, act: Act) {
    let at = NSPoint::new(50., 570.);
    let view = window
        .contentView()
        .and_then(|v| v.hitTest(at))
        .expect("a view under the link");
    let (down, up) = match act {
        Act::Middle => (NSEventType::OtherMouseDown, NSEventType::OtherMouseUp),
        Act::Right => (NSEventType::RightMouseDown, NSEventType::RightMouseUp),
        _ => (NSEventType::LeftMouseDown, NSEventType::LeftMouseUp),
    };
    let flags = match act {
        Act::Command => NSEventModifierFlags::Command,
        Act::Shift => NSEventModifierFlags::Shift,
        Act::Option => NSEventModifierFlags::Option,
        Act::Control => NSEventModifierFlags::Control,
        _ => NSEventModifierFlags::empty(),
    };
    for kind in [down, up] {
        let event: Retained<NSEvent> = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind, at, flags, 0., window.windowNumber(), None, 0, 1, 1.,
        )
        .unwrap();
        let event = match act {
            Act::Middle => middle(&event),
            _ => event,
        };
        match kind {
            NSEventType::LeftMouseDown => view.mouseDown(&event),
            NSEventType::LeftMouseUp => view.mouseUp(&event),
            NSEventType::OtherMouseDown => view.otherMouseDown(&event),
            NSEventType::OtherMouseUp => view.otherMouseUp(&event),
            NSEventType::RightMouseDown => view.rightMouseDown(&event),
            _ => view.rightMouseUp(&event),
        }
    }
}

/// The same press saying it is the middle button, as a mouse's does: AppKit makes no such event
/// for a window by itself, and WebKit reads the button from it.
fn middle(event: &NSEvent) -> Retained<NSEvent> {
    #[repr(C)]
    struct CGEvent([u8; 0]);
    // SAFETY: the opaque type behind CGEventRef.
    unsafe impl RefEncode for CGEvent {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventSetIntegerValueField(event: *mut CGEvent, field: u32, value: i64);
    }
    // SAFETY: a live event's own CGEvent; 3 is kCGMouseEventButtonNumber, 2 the middle button.
    unsafe {
        let raw: *mut CGEvent = msg_send![event, CGEvent];
        CGEventSetIntegerValueField(raw, 3, 2);
        msg_send![NSEvent::class(), eventWithCGEvent: raw]
    }
}

fn post_go(web: &WKWebView, sealed: bool) {
    let js = if sealed {
        "frames[0].frames[0].postMessage('go','*')"
    } else {
        "frames[0].postMessage('go','*')"
    };
    // SAFETY: main-thread WebKit evaluation with nil completion handler.
    unsafe {
        let _: () = msg_send![
            web,
            evaluateJavaScript: &*NSString::from_str(js),
            completionHandler: core::ptr::null::<AnyObject>(),
        ];
    }
}

fn percent(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn make_conn_counter() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let count = Arc::new(AtomicUsize::new(0));
    let bg = count.clone();
    std::thread::spawn(move || {
        while let Ok((_stream, _)) = listener.accept() {
            bg.fetch_add(1, Ordering::SeqCst);
        }
    });
    (addr, count)
}

enum Shown {
    App(Embedded),
    Review(Preview),
}

impl Shown {
    fn web(&self) -> &WKWebView {
        match self {
            Self::App(view) => &view.web,
            Self::Review(view) => &view.web,
        }
    }
}

struct Servers {
    pages: Arc<Mutex<HashMap<String, String>>>,
    ours: Server,
    other: Server,
    far: Server,
}

impl Servers {
    fn new() -> Self {
        let pages: Arc<Mutex<HashMap<String, String>>> = Arc::default();
        let serve = |pages: Arc<Mutex<HashMap<String, String>>>| {
            Server::start(move |path| {
                if let Some(to) = path.strip_prefix("/redir?to=") {
                    return (format!("302 Found\r\nLocation: {to}\r\n"), String::new());
                }
                if path.starts_with("/attach") {
                    return reply(
                        "Content-Disposition: attachment; filename=saved.txt\r\n",
                        "attachment body",
                    );
                }
                let path = path.split('?').next().unwrap_or(path);
                let body = pages.lock().unwrap().get(path).cloned();
                reply("", body.unwrap_or_default())
            })
        };
        Self {
            ours: serve(pages.clone()),
            other: serve(pages.clone()),
            far: serve(pages.clone()),
            pages,
        }
    }
}

/// One way out in one kind of page. Returns what happened.
fn run(
    servers: &Servers,
    window: &NSWindow,
    host: &NSView,
    kind: &str,
    way: &Way,
    number: usize,
) -> End {
    let (name, act, sealed_end, live_end, ours_end) = *way;
    let sealed = matches!(kind, "app" | "data");
    let expected = match kind {
        "live" => live_end,
        "ours" => ours_end,
        _ => sealed_end,
    };
    let title = |web: &WKWebView| {
        unsafe { web.title() }
            .map(|t| t.to_string())
            .unwrap_or_default()
    };
    let server = if kind == "live" {
        &servers.other
    } else {
        &servers.ours
    };
    let path = format!("/p{number}");
    let dest_path = format!("/dest{number}");
    // A sealed page's address is a bare socket: not even a connection may reach it.
    let trap = sealed.then(|| {
        let trap = TcpListener::bind("127.0.0.1:0").unwrap();
        trap.set_nonblocking(true).unwrap();
        trap
    });
    let dest = match &trap {
        Some(trap) => format!("http://{}{dest_path}", trap.local_addr().unwrap()),
        None => servers.far.url(&dest_path),
    };
    // A redirect through another origin than the page's and the destination's.
    let redirect = servers.other.url(&format!("/redir?to={dest}"));
    let own = format!("dest{number}");
    let html = page(name, act, &dest, &redirect, &own, sealed);
    let ours = servers.ours.url("");
    let shown = match kind {
        "app" => Shown::App(Embedded::open(handle(host), &html).unwrap()),
        "data" => {
            let url = format!("data:text/html,{}", percent(&html));
            let address = Page::Address {
                url: &url,
                ours: &ours,
            };
            Shown::Review(Preview::open(handle(host), address).unwrap())
        }
        _ => {
            servers.pages.lock().unwrap().insert(path.clone(), html);
            let address = Page::Address {
                url: &server.url(&path),
                ours: &ours,
            };
            Shown::Review(Preview::open(handle(host), address).unwrap())
        }
    };
    let web = shown.web();
    let said = |what: &str| {
        if sealed {
            title(web) == what
        } else {
            !server.asked(&format!("/saw/{what}")).is_empty()
        }
    };
    wait(&format!("{kind} {name}: never ready"), || {
        said("ready") && green(web)
    });
    if act == Act::Itself {
        post_go(web, sealed);
    } else {
        press(window, act);
    }
    let asked = || {
        !servers.far.asked(&dest_path).is_empty() || !server.asked(&format!("/{own}")).is_empty()
    };
    let seen = || {
        if green(web) && !asked() {
            Stays
        } else if sealed {
            Blank
        } else {
            Moves
        }
    };
    let start = std::time::Instant::now();
    loop {
        spin(0.01);
        let done = if expected == Stays {
            said("handled") && (name != "reload" || green(web))
        } else {
            seen() == expected
        };
        if done || start.elapsed().as_secs() >= 6 {
            break;
        }
    }
    let end = seen();
    if expected == Stays {
        assert!(
            said("handled"),
            "{kind} {name}: attempt was never handled (timed out)"
        );
    }
    if let Some(trap) = trap {
        assert!(
            !asked() && trap.accept().is_err(),
            "{kind} {name}: a sealed page reached the network"
        );
    }
    drop(shown);
    servers.ours.forget();
    servers.other.forget();
    servers.far.forget();
    end
}

/// Every sealed page opens zero TCP connections, including SVG links, shadow roots, detached links,
/// resource hints, nested iframes, `<area>`, `ping` and post-blanking handlers.
fn sealed_connections(window: &NSWindow, host: &NSView) {
    let (addr, conns) = make_conn_counter();
    let at = "style='position:fixed;left:0;top:0;width:200px;height:100px;display:block'";
    let bg = format!("<style>html,body{{margin:0;height:100%;background:{GREEN}}}</style>");
    let wire = "const say=n=>parent.parent.postMessage({width:n},'*');\
        const done=()=>setTimeout(()=>say('handled'),40);\
        addEventListener('load',()=>say('ready'));";
    let click_done = "addEventListener('click',done,false);";
    let gif = "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";

    let cases: Vec<(&str, String, bool, bool)> = vec![
        (
            "base_target_link",
            format!(
                "{bg}<script>{wire}{click_done}</script><base target='_blank'><a {at} href='http://{addr}/base'>go</a>"
            ),
            true,
            false,
        ),
        (
            "base_target_form",
            format!(
                "{bg}<script>{wire}{click_done}</script><base target='_blank'><form action='http://{addr}/bf'><button {at}>go</button></form>"
            ),
            true,
            false,
        ),
        (
            "form_js_submit",
            format!(
                "{bg}<script>{wire}addEventListener('message',e=>{{if(e.data==='go'){{try{{f.submit()}}catch{{}};done();}}}})</script><form id=f action='http://{addr}/fjs' target='_blank'></form>"
            ),
            false,
            false,
        ),
        (
            "svg_href_plain",
            format!(
                "{bg}<script>{wire}</script><svg {at}><a href='http://{addr}/svg'><rect width='200' height='100' fill='blue'/></a></svg>"
            ),
            true,
            true,
        ),
        (
            "svg_href_blank",
            format!(
                "{bg}<script>{wire}{click_done}</script><svg {at}><a href='http://{addr}/svgb' target='_blank'><rect width='200' height='100' fill='blue'/></a></svg>"
            ),
            true,
            false,
        ),
        (
            "svg_xlink_plain",
            format!(
                "{bg}<script>{wire}</script><svg {at} xmlns:xlink='http://www.w3.org/1999/xlink'><a xlink:href='http://{addr}/svgx'><rect width='200' height='100' fill='blue'/></a></svg>"
            ),
            true,
            true,
        ),
        (
            "svg_xlink_blank",
            format!(
                "{bg}<script>{wire}{click_done}</script><svg {at} xmlns:xlink='http://www.w3.org/1999/xlink'><a xlink:href='http://{addr}/svgxb' target='_blank'><rect width='200' height='100' fill='blue'/></a></svg>"
            ),
            true,
            false,
        ),
        (
            "shadow_open_blank",
            format!(
                "{bg}<script>{wire}{click_done}</script><div id=h {at}></div><script>h.attachShadow({{mode:'open'}}).innerHTML=`<a style='display:block;width:200px;height:100px' href='http://{addr}/sho' target='_blank'>go</a>`</script>"
            ),
            true,
            false,
        ),
        (
            "shadow_closed_blank",
            format!(
                "{bg}<script>{wire}{click_done}</script><div id=h {at}></div><script>h.attachShadow({{mode:'closed'}}).innerHTML=`<a style='display:block;width:200px;height:100px' href='http://{addr}/shc' target='_blank'>go</a>`</script>"
            ),
            true,
            false,
        ),
        (
            "decl_shadow_open",
            format!(
                "{bg}<script>{wire}{click_done}</script><div {at}><template shadowrootmode='open'><a style='display:block;width:200px;height:100px' href='http://{addr}/dso' target='_blank'>go</a></template></div>"
            ),
            true,
            false,
        ),
        (
            "detached_links",
            format!(
                "{bg}<script>{wire}addEventListener('message',e=>{{if(e.data==='go'){{const a=document.createElement('a');a.href='http://{addr}/da';a.target='_blank';a.click();HTMLElement.prototype.click.call(a);a.dispatchEvent(new MouseEvent('click'));const r=document.createElement('area');r.href='http://{addr}/dar';r.target='_blank';r.click();r.dispatchEvent(new MouseEvent('click'));const s=document.createElementNS('http://www.w3.org/2000/svg','a');s.setAttribute('href','http://{addr}/dsvg');s.setAttribute('target','_blank');s.dispatchEvent(new MouseEvent('click'));done();}}}})</script>"
            ),
            false,
            false,
        ),
        (
            "hints_img_fetch_ws",
            format!(
                "{bg}<link rel='preconnect' href='http://{addr}/'><link rel='dns-prefetch' href='http://{addr}/'><link rel='preload' as='fetch' href='http://{addr}/pre'><link rel='preload' as='image' href='http://{addr}/prei'><img src='http://{addr}/img'><script>{wire}addEventListener('message',e=>{{if(e.data==='go'){{try{{new WebSocket('ws://{addr}/ws')}}catch{{}};try{{navigator.sendBeacon('http://{addr}/b','x')}}catch{{}};fetch('http://{addr}/f').catch(()=>{{}}).finally(done);}}}})</script>"
            ),
            false,
            false,
        ),
        (
            "nested_srcdoc_ab",
            format!(
                "{bg}<iframe srcdoc=\"<a id=x href='http://{addr}/nsd' target='_blank'>g</a><script>x.click();fetch('http://{addr}/nsdf').catch(()=>{{}});new Image().src='http://{addr}/nsdi';location.href='http://{addr}/nsdl'</script>\"></iframe><iframe id=ab src='about:blank'></iframe><script>{wire}addEventListener('message',e=>{{if(e.data==='go'){{const d=ab.contentDocument;if(d){{d.write(`<a id=x href='http://{addr}/nab' target='_blank'>g</a><img src='http://{addr}/nabi'>`);d.close();d.getElementById('x')?.click();ab.contentWindow?.fetch('http://{addr}/nabf').catch(()=>{{}});}};done();}}}})</script>"
            ),
            false,
            false,
        ),
        (
            "area_blank",
            format!(
                "{bg}<script>{wire}{click_done}</script><img usemap='#m' {at} src='{gif}'><map name='m'><area shape='rect' coords='0,0,200,100' href='http://{addr}/area' target='_blank'></map>"
            ),
            true,
            false,
        ),
        (
            "area_plain",
            format!(
                "{bg}<script>{wire}</script><img usemap='#m' {at} src='{gif}'><map name='m'><area shape='rect' coords='0,0,200,100' href='http://{addr}/areap'></map>"
            ),
            true,
            true,
        ),
        (
            "ping_hash",
            format!(
                "{bg}<script>{wire}</script><a {at} href='#x' ping='http://{addr}/ping'>go</a>"
            ),
            true,
            true,
        ),
        (
            "ping_blank",
            format!(
                "{bg}<script>{wire}{click_done}</script><a {at} href='http://{addr}/ph' target='_blank' ping='http://{addr}/pingb'>go</a>"
            ),
            true,
            false,
        ),
        (
            "after_blank",
            format!(
                "{bg}<script>{wire}addEventListener('pagehide',()=>{{fetch('http://{addr}/ph1');navigator.sendBeacon('http://{addr}/ph2','x');new Image().src='http://{addr}/ph3';}});addEventListener('message',e=>{{if(e.data==='go'){{location.href='http://{addr}/go';setTimeout(()=>{{fetch('http://{addr}/after');new Image().src='http://{addr}/after2'}},10);}}}})</script>"
            ),
            false,
            true,
        ),
    ];

    for (name, html, do_click, blanks) in cases {
        let view = Embedded::open(handle(host), &html).unwrap();
        let title = || {
            unsafe { view.web.title() }
                .map(|t| t.to_string())
                .unwrap_or_default()
        };
        wait(&format!("sealed {name}: never ready"), || {
            title() == "ready" && green(&view.web)
        });
        if do_click {
            press(window, Act::Click);
        } else {
            post_go(&view.web, true);
        }
        if blanks {
            wait(&format!("sealed {name}: never blanked"), || {
                !green(&view.web)
            });
        } else {
            wait(&format!("sealed {name}: never handled"), || {
                title() == "handled"
            });
            assert!(green(&view.web), "sealed {name}: unexpectedly blanked");
        }
        assert_eq!(
            conns.load(Ordering::SeqCst),
            0,
            "sealed {name}: opened a TCP connection"
        );
        drop(view);
    }

    println!("Sealed previews open zero connections");
}

/// Live `RULES`: broken download address (`http://[`), SVG download links (`href` and `xlink:href`),
/// and restoring `download` after click without throwing any error.
fn live_rules(servers: &Servers, window: &NSWindow, host: &NSView) {
    let at = "style='position:fixed;left:0;top:0;width:200px;height:100px;display:block'";
    let bg = format!("<style>html,body{{margin:0;height:100%;background:{GREEN}}}</style>");
    let head = format!(
        "{bg}<script>const say=n=>{{new Image().src='/saw/'+n+'?'+Math.random()}};\
         addEventListener('error',e=>say('err_'+encodeURIComponent(e.message)));\
         addEventListener('load',()=>say('ready'));</script>"
    );
    let ours = servers.ours.url("");

    // 1. Broken download URL (`http://[`): no thrown error, page stays, zero far requests.
    let broken_html = format!(
        "{head}<script>addEventListener('click',()=>setTimeout(()=>say('handled'),40),false);</script>\
         <a {at} href='http://[' download>go</a>"
    );
    servers
        .pages
        .lock()
        .unwrap()
        .insert("/r_broken".into(), broken_html);
    let view = Preview::open(
        handle(host),
        Page::Address {
            url: &servers.other.url("/r_broken"),
            ours: &ours,
        },
    )
    .unwrap();
    wait("r_broken ready", || {
        !servers.other.asked("/saw/ready").is_empty() && green(&view.web)
    });
    press(window, Act::Click);
    wait("r_broken handled", || {
        !servers.other.asked("/saw/handled").is_empty()
    });
    assert!(green(&view.web), "broken download link left page");
    assert!(
        servers.other.asked("/saw/err_").is_empty(),
        "broken download link threw error"
    );
    drop(view);
    servers.other.forget();

    // 2. SVG download links (`href` and `xlink:href`): cross-origin moves; own stays in live and moves in ours.
    for (name, kind, target_url, moves) in [
        ("svg_href_dest", "live", servers.far.url("/svg_d1"), true),
        ("svg_xlink_dest", "live", servers.far.url("/svg_d2"), true),
        ("svg_own_live", "live", "/svg_own_l".to_owned(), false),
        ("svg_own_ours", "ours", "/svg_own_o".to_owned(), true),
    ] {
        let srv = if kind == "live" {
            &servers.other
        } else {
            &servers.ours
        };
        let attr = if name.contains("xlink") {
            format!("xlink:href='{target_url}'")
        } else {
            format!("href='{target_url}'")
        };
        let html = format!(
            "{head}<script>addEventListener('click',()=>setTimeout(()=>say('handled'),40),false);</script>\
             <svg {at} xmlns:xlink='http://www.w3.org/1999/xlink'><a {attr} download><rect width='200' height='100' fill='yellow'/></a></svg>"
        );
        let path = format!("/r_{name}");
        servers.pages.lock().unwrap().insert(path.clone(), html);
        let view = Preview::open(
            handle(host),
            Page::Address {
                url: &srv.url(&path),
                ours: &ours,
            },
        )
        .unwrap();
        wait(&format!("{name} ready"), || {
            !srv.asked("/saw/ready").is_empty() && green(&view.web)
        });
        press(window, Act::Click);
        if moves {
            wait(&format!("{name} moved"), || {
                !servers.far.asked("/svg_d").is_empty() || !srv.asked("/svg_own_").is_empty()
            });
        } else {
            wait(&format!("{name} handled"), || {
                !srv.asked("/saw/handled").is_empty()
            });
            assert!(
                green(&view.web) && srv.asked("/svg_own_").is_empty(),
                "{name}"
            );
        }
        assert!(srv.asked("/saw/err_").is_empty(), "{name} threw error");
        drop(view);
        servers.other.forget();
        servers.ours.forget();
        servers.far.forget();
    }

    // 3. `download` attribute preserved during page's click handler and restored after click.
    let attach = servers.far.url("/attach");
    let attr_html = format!(
        "{head}<a id=a {at} href='{attach}' download='foo.txt' \
         onclick=\"const during=this.getAttribute('download');const observer=new MutationObserver(()=>{{\
         if(this.hasAttribute('download')){{observer.disconnect();parent.postMessage(during+'/'+this.getAttribute('download'),'*')}}}});\
         observer.observe(this,{{attributes:true,attributeFilter:['download']}})\">go</a>"
    );
    servers
        .pages
        .lock()
        .unwrap()
        .insert("/r_attr".into(), attr_html);
    let view = Preview::open(
        handle(host),
        Page::Address {
            url: &servers.other.url("/r_attr"),
            ours: &ours,
        },
    )
    .unwrap();
    wait("r_attr ready", || {
        !servers.other.asked("/saw/ready").is_empty() && green(&view.web)
    });
    // Image requests can be cancelled by the link navigation. Report both values together
    // to the enclosing frame when WebKit has actually restored the attribute.
    super::ask_shell(&view.web, "onmessage=e=>document.title='attr:'+e.data");
    press(window, Act::Click);
    wait("r_attr attachment", || {
        !servers.far.asked("/attach").is_empty()
    });
    // SAFETY: the test reads its own WebKit view on the main thread.
    let title = || unsafe { view.web.title() }.unwrap().to_string();
    wait("r_attr restored", || title().starts_with("attr:"));
    assert_eq!(title(), "attr:foo.txt/foo.txt");
    assert!(green(&view.web), "attachment download did not stay on page");
    assert!(servers.other.asked("/saw/err_").is_empty());
    drop(view);
    servers.other.forget();
    servers.far.forget();
    println!("Live download rules handle broken URLs, SVG links, and attribute restoration");
}

/// The small picture of a live page shows the page its own script took it to, and the small
/// picture of a sealed page that leaves at once is blank with zero connections.
fn pictures(servers: &Servers) {
    for (number, leaves) in [true, false].into_iter().enumerate() {
        let gone = format!("/gone{number}");
        let dest = servers.far.url(&gone);
        let script = if leaves {
            format!("location.href='{dest}'")
        } else {
            format!("window.open('{dest}')")
        };
        let path = format!("/still{number}");
        let html = format!(
            "<style>html,body{{margin:0;height:100%;background:{GREEN}}}</style><script>{script}</script>"
        );
        servers.pages.lock().unwrap().insert(path.clone(), html);
        let got = std::rc::Rc::new(std::cell::RefCell::new(None));
        let kept = got.clone();
        let (url, ours) = (servers.other.url(&path), servers.ours.url(""));
        crate::still_address(url, ours, (300., 600.), 100., move |picture| {
            *kept.borrow_mut() = Some(picture)
        });
        wait("no picture", || got.borrow().is_some());
        let picture: crate::Picture = got.take().flatten().expect("a picture");
        let pixel = &picture.rgba[(20 * 600 + 10) * 4..][..3];
        assert_eq!(pixel[0] > 200, leaves, "{script}: {pixel:?}");
        assert_eq!(!servers.far.asked(&gone).is_empty(), leaves);
        servers.far.forget();
    }

    let (trap_addr, trap_conns) = make_conn_counter();
    let got = std::rc::Rc::new(std::cell::RefCell::new(None));
    let kept = got.clone();
    crate::still(
        format!(
            "<style>html,body{{margin:0;height:100%;background:{GREEN}}}</style><script>location.href='http://{trap_addr}/still'</script>"
        ),
        (300., 600.),
        100.,
        move |picture| *kept.borrow_mut() = Some(picture),
    );
    wait("no sealed still picture", || got.borrow().is_some());
    let picture: crate::Picture = got.take().flatten().expect("sealed still");
    let pixel = &picture.rgba[(20 * 600 + 10) * 4..][..3];
    assert!(
        pixel[0] > 200 && pixel[1] > 200,
        "sealed still was not blank: {pixel:?}"
    );
    assert_eq!(
        trap_conns.load(Ordering::SeqCst),
        0,
        "sealed still connected"
    );
    println!("A still picture leaves its page only as the old review card did");
}

pub(super) fn verify(mtm: MainThreadMarker) {
    let (window, host) = make_window(mtm, 880., 620.);
    super::show(&window);
    let servers = Servers::new();
    let mut wrong = Vec::new();
    let mut number = 0;
    for kind in ["app", "data", "live", "ours"] {
        for way in WAYS {
            number += 1;
            let end =
                objc2::rc::autoreleasepool(|_| run(&servers, &window, &host, kind, way, number));
            let old = match kind {
                "live" => way.3,
                "ours" => way.4,
                _ => way.2,
            };
            if end != old {
                wrong.push(format!("{kind} {}: old {old:?}, here {end:?}", way.0));
            }
        }
    }
    sealed_connections(&window, &host);
    live_rules(&servers, &window, &host);
    window.close();
    pictures(&servers);
    assert!(
        wrong.is_empty(),
        "differs from the old app:\n{}",
        wrong.join("\n")
    );
    println!("Every way out of a preview ends as it did in the old app");
}
