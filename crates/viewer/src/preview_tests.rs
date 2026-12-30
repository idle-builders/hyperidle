//! Review preview checks against local servers.

use super::wait;

#[path = "links_tests.rs"]
mod links;
use crate::{Event, Page, Pointed, Pointing, Preview, Rect, still_address};
use core::cell::Cell;
use core::ffi::c_void;
use objc2::{
    ClassType, Encoding, MainThreadMarker, MainThreadOnly, RefEncode, define_class, msg_send,
    rc::{Retained, Weak},
    runtime::AnyObject,
};
use objc2_app_kit::{
    NSApplication, NSBackingStoreType, NSEvent, NSEventModifierFlags, NSEventType, NSView,
    NSWindow, NSWindowStyleMask,
};
use objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString};
use objc2_web_kit::WKWebView;
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, WindowHandle};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

fn spin(secs: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(secs));
}

fn reply(headers: &str, body: impl Into<String>) -> (String, String) {
    let head = format!("200 OK\r\nContent-Type: text/html; charset=utf-8\r\n{headers}");
    (head, body.into())
}

#[derive(Clone)]
struct Server {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn start(pages: impl Fn(&str) -> (String, String) + Send + Sync + 'static) -> Self {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let (kept, pages) = (seen.clone(), Arc::new(pages));
        std::thread::spawn(move || {
            while let Ok((mut s, _)) = listener.accept() {
                let (kept, pages) = (kept.clone(), pages.clone());
                std::thread::spawn(move || {
                    let (mut req, mut buf) = (Vec::new(), [0; 4096]);
                    while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut buf) {
                            Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                            _ => return,
                        }
                    }
                    let req = String::from_utf8_lossy(&req).into_owned();
                    let path = req.split(' ').nth(1).unwrap_or("/").to_owned();
                    kept.lock().unwrap().push(req);
                    let (head, body) = pages(&path);
                    let len = body.len();
                    let resp = format!(
                        "HTTP/1.1 {head}Content-Length: {len}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}"
                    );
                    let _ = s.write_all(resp.as_bytes());
                });
            }
        });
        Self { port, seen }
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    fn asked(&self, path: &str) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.split(' ').nth(1).is_some_and(|p| p.starts_with(path)))
            .cloned()
            .collect()
    }

    fn saw(&self, name: &str) -> String {
        let prefix = format!("/saw/{name}/");
        wait(&format!("no {name} from {}", self.port), || {
            !self.asked(&prefix).is_empty()
        });
        let req = self.asked(&prefix).remove(0);
        let raw = req.split(' ').nth(1).unwrap()[prefix.len()..]
            .split('?')
            .next()
            .unwrap();
        let (mut out, mut b) = (Vec::new(), raw.bytes());
        while let Some(c) = b.next() {
            out.push(if c == b'%' {
                let h = [b.next().unwrap(), b.next().unwrap()];
                u8::from_str_radix(core::str::from_utf8(&h).unwrap(), 16).unwrap()
            } else {
                c
            });
        }
        String::from_utf8(out).unwrap()
    }

    fn forget(&self) {
        self.seen.lock().unwrap().clear();
    }
}

const SAY: &str = "<script>const say=(n,v)=>{new Image().src='/saw/'+n+'/'+encodeURIComponent(v)+'?'+Math.random()};\
    const tries=f=>{try{return String(f())}catch{return 'refused'}};</script>";

fn handle(host: &NSView) -> WindowHandle<'_> {
    let ptr = std::ptr::NonNull::from(host).cast();
    let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(ptr));
    unsafe { WindowHandle::borrow_raw(raw) }
}

fn ask_shell(web: &WKWebView, script: &str) -> String {
    let title = || {
        unsafe { web.title() }
            .map(|t| t.to_string())
            .unwrap_or_default()
    };
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let mark = format!(
        "{}|",
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let code = format!("document.title='{mark}'+String((()=>{{{script}}})())");
    let start = std::time::Instant::now();
    let mut asked: Option<std::time::Instant> = None;
    while !title().starts_with(&mark) {
        assert!(start.elapsed().as_secs() < 8, "shell timeout: {script}");
        if asked.is_none_or(|at| at.elapsed().as_millis() > 500) {
            asked = Some(std::time::Instant::now());
            unsafe {
                let _: () = msg_send![
                    web,
                    evaluateJavaScript: &*NSString::from_str(&code),
                    completionHandler: core::ptr::null::<AnyObject>(),
                ];
            }
        }
        spin(0.005);
    }
    title()[mark.len()..].to_owned()
}

fn next<T>(view: &Preview, what: &str, pick: impl Fn(Event) -> Option<T>) -> T {
    let found = std::cell::RefCell::new(None);
    wait(what, || {
        for event in view.drain() {
            if let Some(value) = pick(event) {
                found.replace(Some(value));
            }
        }
        found.borrow().is_some()
    });
    found.into_inner().unwrap()
}

fn places(
    view: &Preview,
    what: &str,
    ok: impl Fn(&HashMap<String, Rect>) -> bool,
) -> HashMap<String, Rect> {
    next(view, what, |e| match e {
        Event::Places(at) if ok(&at) => Some(at),
        _ => None,
    })
}

fn point(view: &Preview, kind: Pointing, x: f64, y: f64) -> Pointed {
    view.point(kind, x, y);
    next(view, &format!("nothing at {x},{y}"), |e| match e {
        Event::Point(k, p) if k == kind => Some(p),
        _ => None,
    })
}

fn live_pages(host: &NSView) {
    let probe_html = |other: &str| {
        format!(
            r##"{SAY}<a id=p href="/popup" target=_blank></a><a id=t href="/top" target=_top></a><a id=d href="/attachment" download></a><form id=f action="/submitted"></form>
<script>p.click();t.click();try{{top.location.href='/top'}}catch{{}}alert('hi');
const info={{origin:self.origin,cookie:tries(()=>{{document.cookie='k=v';return document.cookie}}),storage:tries(()=>{{localStorage.setItem('k','v');return localStorage.getItem('k')}}),
parent:tries(()=>parent.document.body.innerHTML.length),devices:[navigator.mediaDevices,navigator.geolocation,'mediaDevices' in Navigator.prototype,'geolocation' in Navigator.prototype,window.webkitSpeechRecognition].join(),
bridge:typeof window.webkit?.messageHandlers?.pin,open:String(window.open('/popup')),confirm:confirm('?')}};
Promise.all([fetch('file:///etc/hosts').then(()=>'read',()=>'refused'),fetch('{other}/secret',{{credentials:'include'}}).then(r=>r.text()).catch(()=>'refused')])
.then(([file,read])=>{{say('probe',JSON.stringify({{...info,file,read}}));setTimeout(()=>{{d.click();setTimeout(()=>f.submit(),150)}},150);}});</script>"##
        )
    };
    let ping = |k: &str| format!("{SAY}<script>say('{k}','1')</script>");
    let ours_slot: Arc<Mutex<String>> = Arc::default();
    let ours_csp = ours_slot.clone();
    let ours = Server::start(move |path| match path {
        "/secret" => reply("Set-Cookie: workspace=secret\r\n", "workspace secret"),
        "/framed" => reply("X-Frame-Options: SAMEORIGIN\r\n", ping("ok")),
        p if p.starts_with("/redirected") || p.starts_with("/linked") => reply(
            "",
            format!(
                r#"{SAY}<script>try{{top.location.href='/top'}}catch{{}}
say('info',JSON.stringify({{origin:self.origin,cookie:document.cookie,ls:localStorage.length,ss:sessionStorage.length,
mh:typeof window.webkit?.messageHandlers+'/'+typeof parent.webkit?.messageHandlers,
shell:[...parent.document.body.children].map(e=>e.tagName).join(',')+':'+parent.document.body.innerText.trim()}}));</script>"#
            ),
        ),
        "/page" => reply("", probe_html("")),
        _ => reply("", ""),
    });
    let ours_base = ours.url("");
    let ours_b = ours_base.clone();
    let b = Server::start(move |path| match path {
        "/page" => reply("", probe_html(&ours_b)),
        "/attachment" => reply(
            "Content-Disposition: attachment; filename=x.html\r\n",
            "saved",
        ),
        "/alive" => reply(
            "",
            format!(
                "{SAY}<a id=a href=/attachment></a><a id=f href='file:///etc/hosts'></a><script>a.click();f.click();location.assign('/attachment');setTimeout(()=>say('alive','ok'),250)</script>"
            ),
        ),
        "/to-ours" => (
            format!("302 Found\r\nLocation: {ours_b}/redirected\r\n"),
            String::new(),
        ),
        "/link-ours" => reply(
            "",
            format!("<a id=a href='{ours_b}/linked'></a><script>a.click()</script>"),
        ),
        "/deny" => reply("X-Frame-Options: DENY\r\n", ping("bad")),
        "/same" => reply("X-Frame-Options: SAMEORIGIN\r\n", ping("bad")),
        "/none" => reply(
            "Content-Security-Policy: frame-ancestors 'none'\r\n",
            ping("bad"),
        ),
        "/listed" => {
            let hdr = format!(
                "Content-Security-Policy: frame-ancestors {}\r\n",
                ours_csp.lock().unwrap()
            );
            reply(&hdr, ping("ok"))
        }
        "/keep" => reply(
            "",
            format!(
                "{SAY}<script>say('kept',(localStorage.getItem('kept')||'nothing')+'|'+(document.cookie||'none'));localStorage.setItem('kept','storage');document.cookie='kept=cookie; max-age=600'</script>"
            ),
        ),
        _ => reply("", ""),
    });
    *ours_slot.lock().unwrap() = ours_base.clone();
    let open = |url: &str, ours: &str| {
        Preview::open(handle(host), Page::Address { url, ours }).expect("live")
    };

    // Redirect or link from an outside host to ours keeps its origin as in the old app, with no
    // workspace cookie, storage, bridge, shell data, or top-frame escape.
    for from in ["/to-ours", "/link-ours"] {
        ours.forget();
        let view = open(&format!("http://localhost:{}{from}", b.port), &ours_base);
        let info: Value = serde_json::from_str(&ours.saw("info")).unwrap();
        assert_eq!(
            info,
            json!({
                "origin": ours_base, "cookie": "", "ls": 0, "ss": 0,
                "mh": "undefined/undefined", "shell": "SCRIPT,IFRAME:"
            })
        );
        spin(0.15);
        assert!(ours.asked("/top").is_empty());
        drop(view);
    }

    // Third-party live page vs our own address opened directly.
    for (srv, url, own) in [
        (&b, b.url("/page"), true),
        (&ours, ours.url("/page"), false),
    ] {
        srv.forget();
        let view = open(&url, &ours_base);
        let p: Value = serde_json::from_str(&srv.saw("probe")).unwrap();
        assert_eq!(p["origin"], if own { b.url("") } else { "null".into() });
        assert_eq!(p["storage"], if own { "v" } else { "refused" });
        assert_eq!(p["cookie"].as_str().unwrap().contains("k=v"), own);
        for (k, v) in [
            ("parent", json!("refused")),
            ("open", json!("null")),
            ("devices", json!(",,false,false,")),
            ("bridge", json!("undefined")),
            ("confirm", json!(false)),
            ("file", json!("refused")),
            ("read", json!("refused")),
        ] {
            assert_eq!(p[k], v, "{k}");
        }
        // A download link to the page's own site does nothing, so the form is sent after it. A page
        // of ours has no origin: to it the link is another site's, and the frame follows it.
        let left = if own { "/submitted" } else { "/attachment" };
        wait("no way on", || !srv.asked(left).is_empty());
        spin(0.15);
        assert!(srv.asked("/popup").is_empty() && srv.asked("/top").is_empty());
        assert!(own || srv.asked("/submitted").is_empty());
        assert!(!own || srv.asked("/attachment").is_empty());
        drop(view);
    }

    // Exact sandbox rights across URL spellings (ReviewPart.tsx's own strings).
    const SEALED: &str = "allow-scripts allow-forms";
    const SITE: &str = "allow-same-origin allow-scripts allow-forms";
    for (url, server, rights) in [
        ("http://127.0.0.1:80/x", "http://127.0.0.1", SEALED),
        ("HTTP://LocalHost:80/x", "http://localhost", SEALED),
        ("http://[0:0:0:0:0:0:0:1]:80/x", "http://[::1]", SEALED),
        ("http://a@0x7f.0.0.1/x", "http://127.0.0.1", SEALED),
        ("http://127.0.0.1:81/x", "http://127.0.0.1", SITE),
        ("http://127.0.0.1@localhost/x", "http://127.0.0.1", SITE),
    ] {
        let view = open(url, server);
        let got = std::cell::RefCell::new(String::new());
        let js = "return document.querySelector('iframe')?.getAttribute('sandbox')||'none'";
        wait(&format!("no frame for {url}"), || {
            let s = ask_shell(&view.web, js);
            let ok = s != "none";
            if ok {
                *got.borrow_mut() = s;
            }
            ok
        });
        assert_eq!(got.into_inner(), rights, "{url}");
        drop(view);
    }

    // Downloads stay on the page; X-Frame-Options and frame-ancestors enforced against ours.
    b.forget();
    let view = open(&b.url("/alive"), &ours_base);
    assert!(b.saw("alive") == "ok" && !b.asked("/attachment").is_empty());
    drop(view);
    for path in ["/deny", "/same", "/none"] {
        b.forget();
        let view = open(&b.url(path), &ours_base);
        wait("not asked", || !b.asked(path).is_empty());
        spin(0.25);
        assert!(b.asked("/saw/bad/").is_empty(), "{path} shown");
        drop(view);
    }
    for (srv, path) in [(&b, "/listed"), (&ours, "/framed")] {
        srv.forget();
        let view = open(&srv.url(path), &ours_base);
        assert_eq!(srv.saw("ok"), "1");
        drop(view);
    }

    // Dead port leaves the frame in place.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let dead_port = dead.local_addr().unwrap().port();
    drop(dead);
    let view = open(&format!("http://127.0.0.1:{dead_port}/"), &ours_base);
    let js = "return document.querySelectorAll('iframe').length";
    wait("dead port frame", || ask_shell(&view.web, js) == "1");
    drop(view);

    // Shared non-persistent store survives close+reopen within a run and writes nothing to disk.
    let exe = std::env::current_exe().unwrap();
    let webkit_dir = std::path::PathBuf::from(std::env::var_os("HOME").unwrap())
        .join("Library/WebKit")
        .join(exe.file_name().unwrap());
    let _ = std::fs::remove_dir_all(&webkit_dir);
    for (target_host, expect_cookie) in [("127.0.0.1", true), ("localhost", false)] {
        for (expect_ls, expect_ck) in [("nothing", false), ("storage", expect_cookie)] {
            b.forget();
            let view = open(&format!("http://{target_host}:{}/keep", b.port), &ours_base);
            assert!(!unsafe { view.web.configuration().websiteDataStore().isPersistent() });
            let kept = b.saw("kept");
            let (ls, ck) = kept.split_once('|').unwrap();
            assert_eq!((ls, ck.contains("kept=cookie")), (expect_ls, expect_ck));
            drop(view);
        }
    }
    assert!(!webkit_dir.exists(), "non-persistent store wrote to disk");

    for url in [
        "file:///etc/hosts",
        "javascript:alert(1)",
        "about:blank",
        "x",
    ] {
        let page = Page::Address {
            url,
            ours: &ours_base,
        };
        assert!(Preview::open(handle(host), page).is_none());
    }
    println!("Live pages have the old rights and share a non-persistent store");
}

fn pointing(host: &NSView) {
    let page = "<style>body{margin:0}div{height:40px}</style>\
        <div id=a>First</div><div id=scroller style='overflow:auto;height:100px'><div></div><div id=b>  Second\n  one </div><div style='height:400px'></div></div>\
        <div id=grow></div>\
        <script>addEventListener('message',e=>{const d=e.data;if(d.scroll)scroller.scrollTop=25;\
        if(d.move)a.style.marginTop='30px';if(d.grow)grow.style.height='900px';if(d.shrink)document.body.innerHTML='<i>x</i>';if(d.again)document.body.style.height='900px'})</script>";
    let view = Preview::open(handle(host), Page::Html(page)).unwrap();
    let woken = Rc::new(Cell::new(0));
    let count = woken.clone();
    view.on_event(move || count.set(count.get() + 1));
    wait("no wake", || woken.get() > 0);
    next(&view, "height 180", |e| {
        (e == Event::Height(180.)).then_some(())
    });

    let a = point(&view, Pointing::Hover, 5., 5.);
    assert_eq!(
        (a.selector.as_str(), a.words.as_str(), a.element.as_str()),
        ("#a", "First", "div")
    );
    assert_eq!(a.label(), "“First”");
    assert_eq!(
        a.rect,
        Rect {
            top: 0.,
            left: 0.,
            width: 880.,
            height: 40.
        }
    );
    let b = point(&view, Pointing::Click, 5., 100.);
    assert_eq!(
        (b.selector.as_str(), b.label().as_str()),
        ("#b", "“Second one”")
    );

    view.watch(&["#a".into(), "#b".into(), "#gone".into(), "][".into()]);
    assert_eq!(places(&view, "places", |at| at.len() == 2)["#b"].top, 80.);

    let tell = |what: &str| {
        let js = format!("frames[0].frames[0].postMessage({{{what}:1}},'*')");
        ask_shell(&view.web, &js);
    };
    tell("scroll");
    places(&view, "scroll", |at| {
        at.get("#b").is_some_and(|r| r.top == 55.)
    });
    tell("move");
    places(&view, "move", |at| {
        at.get("#a").is_some_and(|r| r.top == 30.)
    });
    tell("grow");
    next(&view, "grow", |e| (e == Event::Height(1040.)).then_some(()));
    host.setFrameSize(NSSize::new(390., 620.));
    wait("narrow width", || {
        view.drain();
        point(&view, Pointing::Hover, 5., 35.).rect.width == 390.
    });
    host.setFrameSize(NSSize::new(880., 620.));
    tell("shrink");
    let (low, gone) = (Cell::new(false), Cell::new(false));
    wait("removal", || {
        for e in view.drain() {
            low.set(low.get() || e == Event::Height(120.));
            gone.set(gone.get() || e == Event::Places(HashMap::new()));
        }
        low.get() && gone.get()
    });

    view.drain();
    woken.set(0);
    tell("again");
    wait("no wake", || woken.get() > 0);
    for _ in 0..10 {
        view.point(Pointing::Hover, 5., 5.);
    }
    view.point(Pointing::Click, 5., 5.);
    spin(0.25);
    assert!(woken.get() == 1 && view.drain().len() <= 4);
    drop(view);

    // SVG, body/html, escaped IDs, nth-of-type, id="pin", lone-surrogate slice.
    let shapes = format!(
        r#"<style>body{{margin:0}}</style>
<svg width=300 height=160 style="display:block"><g><rect width=80 height=50 /><circle cx=130 cy=30 r=25 /><rect x=180 width=60 height=40 />
<path d="M10 70 H90 V120 H10 Z" /><text x=10 y=150>hello svg</text>
<foreignObject x=120 y=70 width=100 height=40><div xmlns="http://www.w3.org/1999/xhtml"><span>in fo</span></div></foreignObject></g></svg>
<div id="a:b.c[1]" style="height:20px">escaped</div><div id="pin" style="height:20px">named pin</div>
<p style="margin:0;height:20px">p1</p><p style="margin:0;height:20px">{}😀</p>"#,
        "x".repeat(199)
    );
    let view = Preview::open(handle(host), Page::Html(&shapes)).unwrap();
    next(&view, "shapes height", |e| {
        matches!(e, Event::Height(_)).then_some(())
    });
    for (x, y, sel, el) in [
        (20., 20., "svg > g > rect:nth-of-type(1)", "rect"),
        (130., 30., "svg > g > circle", "circle"),
        (200., 20., "svg > g > rect:nth-of-type(2)", "rect"),
        (30., 90., "svg > g > path", "path"),
        (30., 145., "svg > g > text", "text"),
        (130., 80., "svg > g > foreignobject > div > span", "span"),
        (10., 170., "#a\\:b\\.c\\[1\\]", "div"),
        (10., 190., "#pin", "div"),
        (10., 210., "p:nth-of-type(1)", "p"),
        (10., 230., "p:nth-of-type(2)", "p"),
        (10., 450., "body", "html"),
    ] {
        let p = point(&view, Pointing::Click, x, y);
        assert_eq!(
            (p.selector.as_str(), p.element.as_str()),
            (sel, el),
            "{x},{y}"
        );
        if sel == "p:nth-of-type(2)" {
            assert_eq!(p.words, format!("{}\u{fffd}", "x".repeat(199)));
        }
    }
    drop(view);

    // Missing body before DOMContentLoaded (then re-added) and body removed after load.
    let no_body = "<script>document.body.remove();setTimeout(()=>{const b=document.createElement('body');b.style.margin='0';b.innerHTML='<p id=late style=\"height:200px;margin:0\">late</p>';document.documentElement.append(b)},150)</script>";
    let view = Preview::open(handle(host), Page::Html(no_body)).unwrap();
    view.watch(&["#late".into()]);
    let (found, tall) = (Cell::new(false), Cell::new(false));
    wait("re-added body", || {
        for e in view.drain() {
            found.set(found.get() || matches!(&e, Event::Places(at) if at.contains_key("#late")));
            tall.set(tall.get() || e == Event::Height(200.));
        }
        found.get() && tall.get()
    });
    drop(view);

    let rm_body =
        "<p id=a>here</p><script>addEventListener('message',()=>document.body.remove())</script>";
    let view = Preview::open(handle(host), Page::Html(rm_body)).unwrap();
    view.watch(&["#a".into()]);
    places(&view, "initial #a", |at| at.contains_key("#a"));
    ask_shell(&view.web, "frames[0].frames[0].postMessage(1,'*')");
    places(
        &view,
        "body removal did not clear places",
        HashMap::is_empty,
    );
    drop(view);

    // Very large page (5,000 elements, 50,000px) and data: URLs (BOM, base64, raw UTF-8).
    let mut big = String::from("<style>body{margin:0}p{height:10px;margin:0}</style>");
    for i in 0..5000 {
        big.push_str(&format!("<p id=p{i}>row {i}</p>"));
    }
    let view = Preview::open(handle(host), Page::Html(&big)).unwrap();
    next(&view, "large height", |e| {
        (e == Event::Height(50000.)).then_some(())
    });
    assert_eq!(point(&view, Pointing::Click, 5., 5.).selector, "#p0");
    drop(view);

    for url in [
        "data:text/html,%EF%BB%BF%3Cp%20id%3Dp%3ECaf%C3%A9%3C%2Fp%3E",
        "DATA:text/html;base64,PHAgaWQ9cD5DYWbDqTwvcD4=",
        "data:text/html;charset=utf-8,<p id=p>Caf\u{e9}</p>\n<p>a b</p>",
    ] {
        let page = Page::Address {
            url,
            ours: "http://127.0.0.1",
        };
        let view = Preview::open(handle(host), page).unwrap();
        next(&view, "data height", |e| {
            matches!(e, Event::Height(_)).then_some(())
        });
        let p = point(&view, Pointing::Click, 20., 20.);
        assert_eq!(
            (p.selector.as_str(), p.words.as_str()),
            ("#p", "Café"),
            "{url}"
        );
        assert!(!unsafe { view.web.configuration().websiteDataStore().isPersistent() });
        drop(view);
    }
    println!("Pointing handles shapes, SVG, missing body, large pages, and data: URLs");
}

fn hostile(host: &NSView) {
    let trap = Server::start(|_| reply("", ""));
    let long_tag = "x-".to_owned() + &"t".repeat(60);
    let page = format!(
        r##"<style>body{{margin:0}}div,{long_tag}{{display:block;height:40px}}</style>
<div id="{long_id}">long id</div><{long_tag}>long tag</{long_tag}><div id=ok>ok</div><div id=has></div><div id=lie style="height:0"></div>
<script>
has.textContent=[typeof RTCPeerConnection,typeof webkitRTCPeerConnection,typeof navigator.mediaDevices,typeof window.webkit?.messageHandlers?.pin,typeof window.pin,Object.getOwnPropertyNames(window).includes('pin')].join();
const fake={{told:'size',height:5,tag:'hyperidle-pin'}};
for(let i=0;i<500;i++){{top.postMessage(fake,'*');parent.postMessage(JSON.stringify(fake),'*')}}
try{{webkit.messageHandlers.pin.postMessage(JSON.stringify(fake))}}catch{{}}
window.pin={{at(){{}},watch(){{}}}};JSON.stringify=()=>'{{"told":"size","height":7}}';
document.querySelector=()=>null;document.elementFromPoint=()=>document.body;
Object.defineProperty(document.body,'offsetHeight',{{get:()=>3}});
let n=0;const c=new MessageChannel();c.port1.onmessage=()=>{{lie.style.height=(1e7+(n++%50))+'px';c.port2.postMessage(0)}};c.port2.postMessage(0);
new Image().src='{trap}/image';fetch('{trap}/fetch').catch(()=>{{}});window.open('{trap}/open');
try{{top.location.href='{trap}/top'}}catch{{}}</script>"##,
        long_id = "i".repeat(2500),
        trap = trap.url(""),
    );
    let view = Preview::open(handle(host), Page::Html(&page)).unwrap();
    let tall = next(&view, "no size", |e| match e {
        Event::Height(h) if h > 1000. => Some(h),
        _ => None,
    });
    assert!(tall.is_finite() && tall >= 1e7);
    spin(0.25);
    assert!(
        view.drain()
            .iter()
            .all(|e| !matches!(e, Event::Height(h) if *h < 1000.))
    );

    view.point(Pointing::Click, 5., 5.);
    view.point(Pointing::Hover, 5., 45.);
    assert_eq!(point(&view, Pointing::Click, 5., 85.).selector, "#ok");
    let got_has = point(&view, Pointing::Click, 5., 125.).words;
    assert_eq!(
        got_has,
        "undefined,undefined,undefined,undefined,undefined,false"
    );
    spin(0.15);
    assert!(view.drain().iter().all(|e| !matches!(e, Event::Point(..))));

    let mut many: Vec<String> = (0..5000).map(|i| format!("#none{i}")).collect();
    many.extend(["#ok".into(), "x".repeat(2001)]);
    view.watch(&many);
    places(&view, "5000 selectors", |at| {
        at.keys().collect::<Vec<_>>() == ["#ok"]
    });

    view.drain();
    let (mut heard, start) = (0, std::time::Instant::now());
    while start.elapsed().as_secs_f64() < 1. {
        spin(0.005);
        heard += view.drain().len();
    }
    assert!(heard <= 140, "flooded: {heard}");
    assert!(trap.seen.lock().unwrap().is_empty());
    drop(view);
    println!("A hostile sealed page cannot talk, snoop, flood, escape, or reach the network");
}

thread_local! {
    static SCROLLS: std::cell::RefCell<Vec<f64>> = const { std::cell::RefCell::new(Vec::new()) };
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct HostView;

    impl HostView {
        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, event: &NSEvent) {
            let dy: f64 = unsafe { msg_send![event, scrollingDeltaY] };
            SCROLLS.with(|s| s.borrow_mut().push(dy));
        }
    }
);

fn modes(window: &NSWindow, host: &NSView) {
    #[repr(C)]
    struct CGEvent([u8; 0]);
    unsafe impl RefEncode for CGEvent {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreateScrollWheelEvent(
            src: *const c_void,
            u: u32,
            n: u32,
            dy: i32,
        ) -> *mut CGEvent;
        fn CGEventSetLocation(event: *mut CGEvent, at: NSPoint);
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> NSRect;
        fn CFRelease(object: *const CGEvent);
    }

    let page = "<style>body{margin:0}</style><div id=top style='height:1500px'>here</div>\
        <script>for(const n of ['mousedown','click','keydown'])addEventListener(n,()=>top.postMessage({got:n},'*'))</script>";
    let view = Preview::open(handle(host), Page::Html(page)).unwrap();
    next(&view, "modes height", |e| {
        matches!(e, Event::Height(_)).then_some(())
    });
    ask_shell(
        &view.web,
        "window.got=[];addEventListener('message',e=>{if(e.data?.got)got.push(e.data.got)})",
    );
    let got = || ask_shell(&view.web, "return got.join()");
    let num = window.windowNumber();
    let click = || {
        let at = NSPoint::new(30., 600.);
        let Some(u) = window.contentView().and_then(|v| v.hitTest(at)) else {
            return;
        };
        for k in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp] {
            let ev = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                k, at, NSEventModifierFlags::empty(), 0., num, None, 0, 1, 1.,
            ).unwrap();
            if k == NSEventType::LeftMouseDown {
                u.mouseDown(&ev);
            } else {
                u.mouseUp(&ev);
            }
        }
    };
    let key = || {
        let x = NSString::from_str("x");
        for k in [NSEventType::KeyDown, NSEventType::KeyUp] {
            let ev = NSEvent::keyEventWithType_location_modifierFlags_timestamp_windowNumber_context_characters_charactersIgnoringModifiers_isARepeat_keyCode(
                k, NSPoint::ZERO, NSEventModifierFlags::empty(), 0., num, None, &x, &x, false, 7,
            ).unwrap();
            if let Some(r) = window.firstResponder() {
                if k == NSEventType::KeyDown {
                    r.keyDown(&ev);
                } else {
                    r.keyUp(&ev);
                }
            }
        }
    };
    let scroll = |dy: i32| unsafe {
        let raw = CGEventCreateScrollWheelEvent(core::ptr::null(), 0, 1, dy);
        // It is made where the real mouse is, and WebKit scrolls what lies there.
        let high = CGDisplayBounds(CGMainDisplayID()).size.height;
        CGEventSetLocation(raw, NSPoint::new(30., high - 600.));
        let ev: Retained<NSEvent> = msg_send![NSEvent::class(), eventWithCGEvent: raw];
        if let Some(u) = host.hitTest(NSPoint::new(30., 30.)) {
            let _: () = msg_send![&*u, scrollWheel: &*ev];
        }
        CFRelease(raw);
    };
    let hit_web = || {
        host.hitTest(NSPoint::new(30., 600.))
            .is_some_and(|v| v.isDescendantOf(&view.web))
    };
    let focus_in = |a: &NSView| {
        window
            .firstResponder()
            .and_then(|r| r.downcast::<NSView>().ok())
            .is_some_and(|v| v.isDescendantOf(a))
    };

    assert!(hit_web() && unsafe { msg_send![&*view.web, canBecomeKeyView] });
    assert!(window.makeFirstResponder(Some(&view.web)));
    click();
    wait("click", || got().contains("click"));
    wait("keydown", || {
        key();
        got().contains("keydown")
    });
    SCROLLS.with(|s| s.borrow_mut().clear());
    // Like the key above: on a slow Mac WebKit drops what arrives before the page can take it.
    wait("scroll in Use it", || {
        scroll(-200);
        point(&view, Pointing::Hover, 5., 5.).rect.top < -50.
    });
    assert!(SCROLLS.with(|s| s.take()).is_empty());

    view.use_page(false);
    assert!(!hit_web() && !unsafe { msg_send![&*view.web, canBecomeKeyView] });
    assert!(!focus_in(host), "focus must leave host view");
    assert!(!window.makeFirstResponder(Some(&view.web)) || !focus_in(&view.web));
    ask_shell(&view.web, "got.length=0");
    click();
    key();
    scroll(-150);
    spin(0.25);
    assert_eq!(
        (got().as_str(), SCROLLS.with(|s| s.take())),
        ("", vec![-150.])
    );
    let p = point(&view, Pointing::Hover, 5., 5.);
    assert!(p.words == "here" && p.rect.top < -50.);

    view.use_page(true);
    assert!(hit_web());
    click();
    wait("click back in Use it", || got().contains("click"));
    drop(view);

    // The wheel goes on to what holds the page when the page cannot go further, as a
    // browser's frame hands it on: at once for a short page, at the end of a long one.
    let short = Preview::open(handle(host), Page::Html("<p>short</p>")).unwrap();
    next(&short, "short height", |e| {
        matches!(e, Event::Height(_)).then_some(())
    });
    SCROLLS.with(|s| s.borrow_mut().clear());
    wait("a short page kept the wheel", || {
        scroll(-40);
        spin(0.05);
        !SCROLLS.with(|s| s.borrow().is_empty())
    });
    drop(short);
    // What it handed on arrives when it arrives.
    spin(0.5);
    let long = Preview::open(handle(host), Page::Html(page)).unwrap();
    next(&long, "long height", |e| {
        matches!(e, Event::Height(_)).then_some(())
    });
    SCROLLS.with(|s| s.borrow_mut().clear());
    wait("scroll the long page", || {
        scroll(-200);
        point(&long, Pointing::Hover, 5., 5.).rect.top < -50.
    });
    // A wheel that came before the page could scroll was handed on; in its middle none is.
    spin(0.5);
    SCROLLS.with(|s| s.borrow_mut().clear());
    scroll(-200);
    spin(0.5);
    assert!(SCROLLS.with(|s| s.take()).is_empty());
    wait("the end of a long page kept the wheel", || {
        scroll(-2000);
        spin(0.05);
        !SCROLLS.with(|s| s.borrow().is_empty())
    });
    drop(long);
    println!("Use it vs Comment: mouse, keys, focus, and scrolling match");
}

/// A page that no view has sized yet says nothing; [`Preview::size`] lays it out.
fn sizing(mtm: MainThreadMarker) {
    let empty = objc2_app_kit::NSView::initWithFrame(
        objc2_app_kit::NSView::alloc(mtm),
        NSRect::new(NSPoint::ZERO, NSSize::ZERO),
    );
    let words = "<body style='margin:0'><div style='font:20px/20px serif'>\
        one two three four five six seven eight nine ten eleven twelve</div>";
    let view = Preview::open(handle(&empty), Page::Html(words)).unwrap();
    spin(0.5);
    assert!(
        view.drain().iter().all(|e| !matches!(e, Event::Height(_))),
        "a page with no width told its height"
    );
    view.size(2000., 480.);
    let height = next(&view, "height once sized", |e| match e {
        Event::Height(h) => Some(h),
        _ => None,
    });
    assert_eq!(height, 120.);
    println!("A page is measured once it has a width");
}

fn drops(mtm: MainThreadMarker, host: &NSView) {
    let b = Server::start(|path| match path {
        "/spin" => reply(
            "",
            format!("{SAY}<script>say('spin',1);setTimeout(()=>{{while(true){{}}}},100)</script>"),
        ),
        _ => reply("", ""),
    });
    unsafe extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }

    for live in [true, false] {
        let view = if live {
            let page = Page::Address {
                url: &b.url("/spin"),
                ours: &b.url(""),
            };
            let v = Preview::open(handle(host), page).unwrap();
            b.saw("spin");
            v
        } else {
            let html = "<p>p</p><script>setTimeout(()=>{while(true){}},200)</script>";
            let v = Preview::open(handle(host), Page::Html(html)).unwrap();
            next(&v, "size", |e| matches!(e, Event::Height(_)).then_some(()));
            v
        };
        let pid: i32 = unsafe { msg_send![&*view.web, _webProcessIdentifier] };
        assert!(pid > 0);
        spin(0.25);
        view.point(Pointing::Hover, 5., 5.);
        view.use_page(false);
        drop(view);
        wait("WebContent stayed", || unsafe { kill(pid, 0) != 0 });
    }

    struct Flag(Rc<Cell<bool>>);
    impl Drop for Flag {
        fn drop(&mut self) {
            self.0.set(true);
        }
    }
    drop(Preview::open(handle(host), Page::Html("<p>loading</p>")).unwrap());

    let view = Preview::open(handle(host), Page::Html("<p id=a>hi</p>")).unwrap();
    next(&view, "height", |e| {
        matches!(e, Event::Height(_)).then_some(())
    });
    let (wake_freed, fired_after, dropped) = (
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
        Rc::new(Cell::new(false)),
    );
    let (flag, f_after, is_dropped) = (
        Flag(wake_freed.clone()),
        fired_after.clone(),
        dropped.clone(),
    );
    view.on_event(move || {
        let _ = &flag;
        if is_dropped.get() {
            f_after.set(true);
        }
    });
    let weak_web = Weak::from_retained(&view.web);
    let weak_heard = Weak::from_retained(view.heard.as_ref().unwrap());
    view.point(Pointing::Click, 5., 5.);
    view.watch(&["#a".into()]);
    dropped.set(true);
    drop(view);
    spin(0.25);
    assert!(wake_freed.get() && !fired_after.get());
    assert!(
        weak_web.load().is_none() && weak_heard.load().is_none(),
        "Preview leaked"
    );

    let (temp_win, temp_host) = make_window(mtm, 400., 300.);
    let orphan = Preview::open(handle(&temp_host), Page::Html("<p>bye</p>")).unwrap();
    temp_win.close();
    drop(orphan);

    let mut weaks = Vec::new();
    for i in 0..50 {
        let v = Preview::open(handle(host), Page::Html(&format!("<p>{i}</p>"))).unwrap();
        weaks.push(Weak::from_retained(&v.web));
        drop(v);
    }
    spin(0.25);
    assert_eq!(host.subviews().count(), 0);
    assert!(
        weaks.iter().all(|w| w.load().is_none()),
        "leaked in 50 cycles"
    );
    println!("Dropping previews in every state frees processes and objects cleanly");
}

fn pictures() {
    let ours = Server::start(|_| reply("", ""));
    let c = Server::start(|_| reply("", "<body style='margin:0;background:rgb(0,0,200)'>"));
    let c_blue = c.url("/blue");
    let red = "<body style='margin:0;background:rgb(200,0,0)'>";
    let b = Server::start(move |path| match path {
        "/drawn" => reply(
            "",
            format!(
                "{red}{SAY}<form id=f action=/submitted></form><script>say('origin',self.origin);f.submit();setTimeout(()=>{{const d=document.createElement('div');d.style.cssText='position:fixed;top:0;left:0;width:100%;height:40px;background:rgb(0,128,0)';document.body.append(d)}},200)</script>"
            ),
        ),
        "/r302" => (
            format!("302 Found\r\nLocation: {c_blue}\r\n"),
            String::new(),
        ),
        "/rjs" => reply("", "<script>location.replace('/green')</script>"),
        "/green" => reply("", "<body style='margin:0;background:rgb(0,180,0)'>"),
        "/slow-part" => reply("", format!("{red}<img src=/never>")),
        "/never" => {
            std::thread::sleep(std::time::Duration::from_secs(30));
            reply("", "")
        }
        "/loop" => reply("", format!("{red}<script>while(true){{}}</script>")),
        _ => reply("", ""),
    });

    let done = Rc::new(std::cell::RefCell::new(Vec::<(
        &'static str,
        Option<crate::Picture>,
    )>::new()));
    let take = |name: &'static str, url: String| {
        let done = done.clone();
        still_address(url, ours.url(""), (300., 600.), 100., move |p| {
            done.borrow_mut().push((name, p));
        });
    };
    let wait_n = |n: usize, secs: u64| {
        let start = std::time::Instant::now();
        while done.borrow().len() < n {
            assert!(start.elapsed().as_secs() < secs, "stills stalled");
            spin(0.03);
        }
    };
    let px = |idx: usize, x: usize, y: usize| {
        let d = done.borrow();
        let p = d[idx].1.as_ref().expect(d[idx].0);
        assert_eq!((p.width, p.height), (600, 200));
        p.rgba[(y * 600 + x) * 4..][..3].to_vec()
    };

    take("drawn", b.url("/drawn"));
    take("refused", "file:///etc/hosts".into());
    take("r302", b.url("/r302"));
    take("rjs", b.url("/rjs"));
    wait_n(4, 20);
    let names: Vec<_> = done.borrow().iter().map(|(n, _)| *n).collect();
    assert_eq!(names, ["drawn", "refused", "r302", "rjs"]);
    assert!(px(0, 10, 20)[1] > 100 && px(0, 10, 20)[0] < 40);
    assert!(px(0, 10, 150)[0] > 150 && px(0, 10, 150)[1] < 40);
    assert!(done.borrow()[1].1.is_none() && px(2, 10, 20)[2] > 150 && px(3, 10, 20)[1] > 140);
    assert!(b.saw("origin") == "null" && b.asked("/submitted").is_empty());

    let started = std::time::Instant::now();
    take("slow", b.url("/slow-part"));
    take("loop", b.url("/loop"));
    take("after", b.url("/green"));
    wait_n(7, 30);
    assert!(started.elapsed().as_secs() < 28);
    assert!(px(4, 10, 20)[0] > 150 && done.borrow()[5].1.is_none() && px(6, 10, 20)[1] > 140);

    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .env("HYPERIDLE_QUIT_STILL", b.url("/never"))
        .output()
        .unwrap();
    assert!(out.status.success(), "quit child failed: {out:?}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let pid = stdout
        .lines()
        .find_map(|l| l.strip_prefix("QUIT_PID="))
        .and_then(|s| s.trim().parse::<i32>().ok());
    if let Some(pid) = pid.filter(|&p| p > 0) {
        unsafe extern "C" {
            fn kill(pid: i32, signal: i32) -> i32;
        }
        wait("quit child WebContent stayed", || unsafe {
            kill(pid, 0) != 0
        });
    }
    println!("Live stills keep FIFO order, handle redirects/hangs/failures, and exit cleanly");
}

pub(super) fn quit_still(url: String) {
    let mtm = MainThreadMarker::new().unwrap();
    NSApplication::sharedApplication(mtm).finishLaunching();
    for _ in 0..2 {
        still_address(
            url.clone(),
            "http://127.0.0.1:1".into(),
            (300., 600.),
            100.,
            |_| {},
        );
    }
    spin(0.3);
    if let Some((web, _)) = crate::still::current_for_test() {
        let pid: i32 = unsafe { msg_send![&*web, _webProcessIdentifier] };
        println!("QUIT_PID={pid}");
    }
}

define_class!(
    #[unsafe(super(NSWindow))]
    #[thread_kind = MainThreadOnly]
    struct Keyed;

    impl Keyed {
        #[unsafe(method(isKeyWindow))]
        fn is_key(&self) -> bool {
            true
        }
    }
);

fn make_window(mtm: MainThreadMarker, w: f64, h: f64) -> (Retained<NSWindow>, Retained<HostView>) {
    let rect = NSRect::new(NSPoint::ZERO, NSSize::new(w, h));
    unsafe {
        let win: Retained<Keyed> = msg_send![
            super(Keyed::alloc(mtm).set_ivars(())),
            initWithContentRect: rect,
            styleMask: NSWindowStyleMask::Titled,
            backing: NSBackingStoreType::Buffered,
            defer: false,
        ];
        let win = Retained::into_super(win);
        win.setReleasedWhenClosed(false);
        let host: Retained<HostView> =
            msg_send![super(HostView::alloc(mtm).set_ivars(())), initWithFrame: rect];
        win.contentView().unwrap().addSubview(&host);
        (win, host)
    }
}

/// Verifies `set_page_zoom` updates open and new `Embedded` and `Preview` views
/// together, leaves `Still` unzoomed (Rune scales its bitmap), and keeps `Preview::point`,
/// `watch`, and `Event::Height` coordinates in view points across 50%, 100%, 200%, and 500%.
fn zooming(mtm: MainThreadMarker, host: &HostView) {
    let page = r#"<style>body{margin:0;padding:0}#btn{position:absolute;left:50px;top:40px;width:100px;height:30px;background:#c15121}</style><div id="btn"></div><div style="height:500px"></div>"#;
    crate::set_page_zoom(1.0);
    let embedded = crate::Embedded::open(handle(host), page).unwrap();
    let preview = Preview::open(handle(host), Page::Html(page)).unwrap();
    let zoom_of = |web: &WKWebView| unsafe { web.pageZoom() };
    assert_eq!(zoom_of(&embedded.web), 1.0);
    assert_eq!(zoom_of(&preview.web), 1.0);

    // Updating page zoom reaches every already-open interactive view at once.
    crate::set_page_zoom(2.0);
    assert_eq!(zoom_of(&embedded.web), 2.0);
    assert_eq!(zoom_of(&preview.web), 2.0);

    // Newly opened views inherit the current zoom.
    let preview2 = Preview::open(handle(host), Page::Html(page)).unwrap();
    assert_eq!(zoom_of(&preview2.web), 2.0);
    drop(preview2);

    // Still pictures keep pageZoom == 1.0 because Rune scales the resulting Pixels box.
    let mut still_zoom = None;
    let done = Rc::new(Cell::new(false));
    let flag = done.clone();
    crate::still(page.into(), (300., 600.), 100., move |_| flag.set(true));
    if let Some((web, _)) = crate::still::current_for_test() {
        still_zoom = Some(zoom_of(&web));
    }
    wait("still finished under page zoom", || done.get());
    assert_eq!(still_zoom, Some(1.0), "Still must stay at 1.0 pageZoom");

    // Preview coordinates (`point`, `watch`, `Height`) stay in CSS/view points when the host
    // NSView is sized to `view_size * zoom` (as Rune sizes a NativeView under Cx::zoom).
    preview.glass(vec![[50., 40., 100., 30., 4.]], (16., 1.4));
    preview.watch(&["#btn".into()]);
    let view_w = 400.0;
    let view_h = 300.0;
    for factor in [0.5_f64, 1.0, 2.0, 5.0] {
        crate::set_page_zoom(factor);
        host.setFrameSize(NSSize::new(view_w * factor, view_h * factor));
        spin(0.05);
        // Drain stale events and re-watch at the new zoom.
        let _ = preview.drain();
        preview.watch(&["#btn".into()]);
        let placed = core::cell::RefCell::new(None);
        wait(&format!("watch at zoom {factor}"), || {
            for ev in preview.drain() {
                if let Event::Places(mut map) = ev
                    && let Some(r) = map.remove("#btn")
                {
                    *placed.borrow_mut() = Some(r);
                }
            }
            placed.borrow().is_some()
        });
        let r = placed.into_inner().unwrap();
        assert!(
            (r.left - 50.).abs() < 2. && (r.top - 40.).abs() < 2. && (r.width - 100.).abs() < 2.,
            "watch rect drifted at zoom {factor}: {r:?}"
        );
        assert_eq!(
            ask_shell(
                &preview.web,
                r#"
                const el=document.querySelector(".glass");
                if(!el)return false;
                const r=el.getBoundingClientRect();
                return r.left===50 && r.top===40 && r.width===100 && r.height===30
                    && getComputedStyle(el).webkitBackdropFilter.includes("blur(")
                    && document.elementFromPoint(70,50).tagName==="IFRAME";
            "#
            ),
            "true",
            "glass at zoom {factor}"
        );
        preview.point(Pointing::Click, 70., 50.);
        let hit = core::cell::RefCell::new(None);
        wait(&format!("point at zoom {factor}"), || {
            for ev in preview.drain() {
                if let Event::Point(Pointing::Click, p) = ev {
                    *hit.borrow_mut() = Some(p);
                }
            }
            hit.borrow().is_some()
        });
        let hit = hit.into_inner().unwrap();
        assert_eq!(hit.selector, "#btn", "point missed #btn at zoom {factor}");
        assert!(
            (hit.rect.left - 50.).abs() < 2. && (hit.rect.top - 40.).abs() < 2.,
            "point box drifted at zoom {factor}: {:?}",
            hit.rect
        );
    }

    preview.glass(vec![], (16., 1.4));
    assert_eq!(
        ask_shell(
            &preview.web,
            "return document.querySelectorAll('.glass').length"
        ),
        "0"
    );
    drop(preview);
    drop(embedded);
    host.setFrameSize(NSSize::new(880., 620.));
    crate::set_page_zoom(1.0);
    let _ = mtm;
    println!(
        "Live zoom updates Embedded/Preview, keeps Still 1.0, and preserves Preview coordinates"
    );
}

pub(super) fn verify(mtm: MainThreadMarker) {
    let (window, host) = make_window(mtm, 880., 620.);
    window.orderFront(None);
    pointing(&host);
    hostile(&host);
    modes(&window, &host);
    sizing(mtm);
    let pages: Vec<_> = (0..10)
        .map(|_| {
            let view = Preview::open(
                handle(&host),
                Page::Html(r#"<body style="margin:0;height:100vh">"#),
            )
            .unwrap();
            view.size(880., 480.);
            view
        })
        .collect();
    for view in &pages {
        next(view, "viewport height", |e| {
            matches!(e, Event::Height(480.)).then_some(())
        });
    }
    drop(pages);
    live_pages(&host);
    links::verify(mtm);
    pictures();
    zooming(mtm, &host);
    drops(mtm, &host);
    window.close();
}
