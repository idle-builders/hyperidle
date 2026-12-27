#[cfg(target_os = "macos")]
#[path = "preview_tests.rs"]
mod preview;

#[cfg(target_os = "macos")]
pub(super) fn quit_still(url: String) {
    preview::quit_still(url);
}

#[cfg(target_os = "macos")]
fn wait(what: &str, done: impl Fn() -> bool) {
    let start = std::time::Instant::now();
    while !done() {
        assert!(start.elapsed().as_secs() < 8, "{what}");
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.03));
    }
}

/// The isolation of one host: the hostile page stays in its box at each size it is given, and
/// no one can load another address in it.
#[cfg(target_os = "macos")]
fn sealed(web: &WKWebView, direct: &str, name: &str, resize: impl Fn(f64)) {
    unsafe {
        assert!(!web.configuration().websiteDataStore().isPersistent());
        assert_eq!(web.microphoneCaptureState(), WKMediaCaptureState::None);
        assert_eq!(web.cameraCaptureState(), WKMediaCaptureState::None);
    }
    let title = || {
        unsafe { web.title() }
            .map(|t| t.to_string())
            .unwrap_or_default()
    };
    for width in [760., 420.] {
        resize(width);
        wait(&format!("no isolated response at {width} ({name})"), || {
            let title = title();
            assert!(
                !title.starts_with("FAIL:"),
                "security check failed: {title}"
            );
            title.parse() == Ok(width as usize)
        });
        println!("Isolated, interactive WebKit at {width}px ({name})");
    }
    // Direct host loadRequest must be cancelled by WKNavigationDelegate: URL stays about:blank
    // and zero HTTP request bytes are sent.
    unsafe {
        let url =
            NSURL::URLWithString(&NSString::from_str(&format!("http://{direct}/direct"))).unwrap();
        let _ = web.loadRequest(&NSURLRequest::requestWithURL(&url));
    }
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.5));
    let current = unsafe { web.URL() }
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string());
    assert_eq!(
        current.as_deref(),
        Some("about:blank"),
        "navigation delegate failed to cancel direct loadRequest ({name})"
    );
}

/// A window with a plain view in it, as Rune gives a place to an app.
#[cfg(target_os = "macos")]
fn hosting(mtm: MainThreadMarker) -> (Retained<NSWindow>, Retained<NSView>) {
    let rect = NSRect::new(NSPoint::ZERO, NSSize::new(880., 620.));
    // SAFETY: main-thread AppKit objects, kept by the caller.
    unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        let host = NSView::initWithFrame(NSView::alloc(mtm), rect);
        window.contentView().unwrap().addSubview(&host);
        window.orderFront(None);
        (window, host)
    }
}

#[cfg(target_os = "macos")]
fn open_in(host: &NSView, html: &str) -> super::Embedded {
    let ns_view = std::ptr::NonNull::from(host).cast();
    let raw = RawWindowHandle::AppKit(AppKitWindowHandle::new(ns_view));
    // SAFETY: `host` outlives the borrowed handle.
    super::Embedded::open(unsafe { WindowHandle::borrow_raw(raw) }, html).unwrap()
}

#[cfg(target_os = "macos")]
fn subviews(view: &NSView) -> usize {
    view.subviews().count()
}

/// What an embedded view paints: a green page painted into the host view, checked via AppKit's
/// own display bitmap.
#[cfg(target_os = "macos")]
fn paints(host: &NSView) {
    let plain = "<div style='position:fixed;inset:0;background:rgb(0,128,0)'></div>";
    host.setFrameSize(NSSize::new(552., 800.));
    let view = open_in(host, plain);
    wait("page did not load", || !unsafe { view.web.isLoading() });
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.5));
    // SAFETY: AppKit's own view-display capture on the main thread.
    unsafe {
        let bounds = view.web.bounds();
        let bitmap: Retained<AnyObject> =
            msg_send![&*view.web, bitmapImageRepForCachingDisplayInRect: bounds];
        let _: () = msg_send![&*view.web, cacheDisplayInRect: bounds, toBitmapImageRep: &*bitmap];
        let color: Retained<AnyObject> = msg_send![&*bitmap, colorAtX: 100isize, y: 100isize];
        let green: f64 = msg_send![&*color, greenComponent];
        let red: f64 = msg_send![&*color, redComponent];
        assert!((0.4..0.62).contains(&green) && red < 0.3, "{red} {green}");
        println!("Embedded WebKit paints its page");
    }
}

/// The still picture of a page: its top, at two pixels a point, painted as the page draws it.
#[cfg(target_os = "macos")]
fn pictures_still() {
    let page = "<body style='margin:0'><div style='height:40px;background:rgb(0,128,0)'></div>\
        <div style='height:900px;background:rgb(200,0,0)'></div>";
    let got = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    for _ in 0..3 {
        let got = got.clone();
        super::still(page.into(), (300., 600.), 100., move |picture| {
            got.borrow_mut().push(picture)
        });
    }
    wait("no pictures", || got.borrow().len() == 3);
    for picture in got.take() {
        let picture = picture.expect("a picture");
        assert_eq!((picture.width, picture.height), (600, 200));
        let at = |x: usize, y: usize| &picture.rgba[(y * 600 + x) * 4..][..4];
        assert!(
            at(10, 20)[1] > 100 && at(10, 20)[0] < 40,
            "{:?}",
            at(10, 20)
        );
        assert!(
            at(10, 150)[0] > 150 && at(10, 150)[1] < 40,
            "{:?}",
            at(10, 150)
        );
    }
    // A page that never finishes gives way to the next one.
    let hung = "<script>while(true){}</script>";
    let after = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    for html in [hung, page] {
        let after = after.clone();
        super::still(html.into(), (300., 600.), 100., move |picture| {
            after.borrow_mut().push(picture)
        });
    }
    wait("hung page blocked later still", || {
        after.borrow().len() == 2
    });
    let results = after.take();
    assert!(results[0].is_none(), "hung page should fail with None");
    let ok = results[1]
        .as_ref()
        .expect("later preview after hang must succeed");
    assert_eq!((ok.width, ok.height), (600, 200));

    // So does one that fails to load, or whose process is gone.
    for kind in ["provisional", "nav", "terminate"] {
        let results = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        for html in [hung, page] {
            let results = results.clone();
            super::still(html.into(), (300., 600.), 100., move |picture| {
                results.borrow_mut().push(picture)
            });
        }
        let (web, delegate) = super::still::current_for_test().expect("current still");
        unsafe {
            match kind {
                "provisional" => {
                    let _: () = msg_send![
                        &*delegate,
                        webView: &*web,
                        didFailProvisionalNavigation: core::ptr::null::<AnyObject>(),
                        withError: core::ptr::null::<AnyObject>(),
                    ];
                }
                "nav" => {
                    let _: () = msg_send![
                        &*delegate,
                        webView: &*web,
                        didFailNavigation: core::ptr::null::<AnyObject>(),
                        withError: core::ptr::null::<AnyObject>(),
                    ];
                }
                _ => {
                    let _: () = msg_send![
                        &*delegate,
                        webViewWebContentProcessDidTerminate: &*web,
                    ];
                }
            }
        }
        wait(&format!("{kind} failure blocked later still"), || {
            results.borrow().len() == 2
        });
        let got = results.take();
        assert!(got[0].is_none(), "{kind} failure should yield None");
        let ok = got[1].as_ref().expect("later preview must succeed");
        assert_eq!((ok.width, ok.height), (600, 200));
    }
    println!("A still picture of a page is painted");
}

#[cfg(target_os = "macos")]
thread_local! {
    static REACHED: std::cell::RefCell<Vec<isize>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(target_os = "macos")]
objc2::define_class!(
    /// The app around an embedded page, noting the mouse buttons that reach it.
    // SAFETY: a plain NSView; no ivars and no Drop.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct Around;

    impl Around {
        #[unsafe(method(otherMouseDown:))]
        fn down(&self, event: &NSEvent) {
            REACHED.with(|all| all.borrow_mut().push(event.buttonNumber()));
        }

        #[unsafe(method(otherMouseUp:))]
        fn up(&self, event: &NSEvent) {
            REACHED.with(|all| all.borrow_mut().push(-event.buttonNumber()));
        }
    }
);

/// The mouse's Back and Forward buttons over a page are the app's; the middle one is the page's.
#[cfg(target_os = "macos")]
fn hands_on_back_and_forward(mtm: MainThreadMarker) {
    #[repr(C)]
    struct CGEvent([u8; 0]);
    // SAFETY: the opaque type behind CGEventRef.
    unsafe impl RefEncode for CGEvent {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CGEvent", &[]));
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGEventCreateMouseEvent(
            source: *const c_void,
            kind: u32,
            at: NSPoint,
            button: u32,
        ) -> *mut CGEvent;
        fn CFRelease(object: *const CGEvent);
    }
    let rect = NSRect::new(NSPoint::ZERO, NSSize::new(300., 200.));
    // SAFETY: main-thread AppKit; each event is made, handed over and released here.
    unsafe {
        let around: Retained<Around> =
            msg_send![super(Around::alloc(mtm).set_ivars(())), initWithFrame: rect];
        let view = open_in(&around, "<p>Page</p>");
        for button in [2, 3, 4] {
            // kCGEventOtherMouseDown and kCGEventOtherMouseUp.
            for kind in [25, 26] {
                let raw = CGEventCreateMouseEvent(std::ptr::null(), kind, NSPoint::ZERO, button);
                let event: Retained<NSEvent> = msg_send![NSEvent::class(), eventWithCGEvent: raw];
                if kind == 25 {
                    view.web.otherMouseDown(&event);
                } else {
                    view.web.otherMouseUp(&event);
                }
                CFRelease(raw);
            }
        }
    }
    assert_eq!(REACHED.with(|all| all.take()), [3, -3, 4, -4]);
    println!("Back and Forward over a page reach the app");
}

#[cfg(target_os = "macos")]
use core::ffi::c_void;
#[cfg(target_os = "macos")]
use objc2::{
    ClassType, Encoding, MainThreadMarker, MainThreadOnly, RefEncode, msg_send, rc::Retained,
    runtime::AnyObject,
};
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSBackingStoreType, NSEvent, NSView, NSWindow, NSWindowStyleMask};
#[cfg(target_os = "macos")]
use objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString, NSURL, NSURLRequest};
#[cfg(target_os = "macos")]
use objc2_web_kit::{WKMediaCaptureState, WKWebView};
#[cfg(target_os = "macos")]
use raw_window_handle::{AppKitWindowHandle, RawWindowHandle, WindowHandle};

#[cfg(target_os = "macos")]
pub(super) fn verify() {
    if std::env::var_os("HYPERIDLE_TEST_WEBKIT").is_none() {
        return;
    }
    use objc2_app_kit::NSApplication;

    // Non-main thread must return None cleanly without touching AppKit/WebKit.
    assert!(
        std::thread::spawn(|| super::Window::open("<p>worker</p>").is_none())
            .join()
            .unwrap()
    );

    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();
    pictures_still();
    let make_trap = |name: &'static str| {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let hits = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let hits_bg = hits.clone();
        std::thread::spawn(move || {
            use std::io::Read;
            while let Ok((mut s, _)) = l.accept() {
                let _ = s.set_read_timeout(Some(std::time::Duration::from_millis(500)));
                let mut buf = [0u8; 512];
                let res = s.read(&mut buf);
                hits_bg.lock().unwrap().push(format!(
                    "{name}: {:?}",
                    res.map(|n| String::from_utf8_lossy(&buf[..n]).into_owned())
                ));
            }
        });
        (addr, hits)
    };
    let (a_link, h_link) = make_trap("link");
    let (a_blank, h_blank) = make_trap("blank");
    let (a_detached, h_detached) = make_trap("detached");
    let (a_top, h_top) = make_trap("top");
    let (a_preconnect, h_preconnect) = make_trap("preconnect");
    let a_preconnect_localhost = a_preconnect.replace("127.0.0.1", "localhost");
    let (a_form, h_form) = make_trap("form");
    let (a_img, h_img) = make_trap("img");
    let (a_css, h_css) = make_trap("css");
    let (a_js, h_js) = make_trap("js");
    let (a_frame, h_frame) = make_trap("frame");
    let (a_ws, h_ws) = make_trap("ws");
    let (a_beacon, h_beacon) = make_trap("beacon");
    let (a_fetch, h_fetch) = make_trap("fetch");
    let (a_nav, h_nav) = make_trap("nav");
    let (a_meta, h_meta) = make_trap("meta");
    let (a_direct, h_direct) = make_trap("direct");
    let udp_trap = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    udp_trap.set_nonblocking(true).unwrap();

    // Include full document tags, attribute breakout characters (&quot;"&</iframe>),
    // preconnect, link/popup/detached clicks, forms, meta-refresh, subresources, and WebRTC probes.
    let html = r##"<!doctype html><html><head>
    <base href="http://A_META/">
    <link rel="preconnect" href="http://A_PRECONNECT/">
    <link rel="preconnect" href="http://A_PRECONNECT_LH/">
    <link rel="stylesheet" href="http://A_CSS/css">
    </head><body>
    <p id="esc">&quot;"&amp;</iframe></p>
    <button id="add" onclick="this.textContent='2 seats'">Add seat</button>
    <a id="hash" href="#ok" onclick="window.__hashOk=true;event.preventDefault()">in-page</a>
    <a id="lnk" href="http://A_LINK/link">link</a>
    <a id="lnk2" href="http://A_BLANK/blank" target="_blank">blank</a>
    <a id="lnk3" href="http://A_TOP/top" target="_top">top</a>
    <form id="fm" action="http://A_FORM/form"><button type="submit">go</button></form>
    <img src="http://A_IMG/img">
    <script src="http://A_JS/js"></script>
    <iframe src="http://A_FRAME/frame"></iframe>
    <script>
    let isolated=false;
    try{void parent.document.body}catch{isolated=true}
    let noStorage=false;
    try{void localStorage.length}catch{noStorage=true}
    document.getElementById('add').click();
    document.getElementById('hash').click();
    let childRtc='blocked';
    try{
      const f=document.createElement('iframe');
      document.body.appendChild(f);
      if(f.contentWindow && (f.contentWindow.RTCPeerConnection || f.contentWindow.webkitRTCPeerConnection)){
        childRtc='leaked_blank';
      }
    }catch{}
    let srcdocRtc='pending';
    const f2=document.createElement('iframe');
    f2.srcdoc='<script>parent.postMessage({srcdocRtc:typeof RTCPeerConnection,wrtc:typeof webkitRTCPeerConnection},"*")<\/script>';
    addEventListener('message',e=>{if(e.data && 'srcdocRtc' in e.data)srcdocRtc=e.data.srcdocRtc+'/'+e.data.wrtc;});
    document.body.appendChild(f2);
    const openBlocked = window.open('http://A_BLANK/open') === null;
    const noMicApi = typeof navigator.mediaDevices === 'undefined' && typeof navigator.getUserMedia === 'undefined' && typeof navigator.webkitGetUserMedia === 'undefined';
    const blocked = isolated && noStorage && childRtc==='blocked' && openBlocked && noMicApi && typeof RTCPeerConnection==='undefined' && typeof window.webkit?.messageHandlers==='undefined';
    async function check(){
      try{new WebSocket('ws://A_WS/ws')}catch{}
      try{navigator.sendBeacon('http://A_BEACON/beacon','x')}catch{}
      try{document.getElementById('lnk2').click()}catch{}
      try{document.getElementById('lnk3').click()}catch{}
      try{
        const d=document.createElement('a');
        d.href='http://A_DETACHED/detached';
        d.target='_blank';
        d.click();
        d.dispatchEvent(new MouseEvent('click'));
      }catch{}
      try{document.getElementById('fm').submit()}catch{}
      await new Promise(r=>setTimeout(r,200));
      try{await fetch('http://A_FETCH/probe',{mode:'no-cors'})}catch{
        if(!blocked || !window.__hashOk || (srcdocRtc!=='pending' && srcdocRtc!=='undefined/undefined')){
          parent.parent.postMessage({width:'FAIL:'+JSON.stringify({isolated,noStorage,childRtc,srcdocRtc,openBlocked,noMicApi,hashOk:!!window.__hashOk,rtc:typeof RTCPeerConnection,mh:typeof window.webkit?.messageHandlers})},'*');
          return;
        }
        if(document.querySelector('button').textContent==='2 seats'){
          const tell=()=>{
            parent.parent.postMessage({width:innerWidth},'*');
            // Each way of leaving, last: the page is gone after it, as in the old app.
            if(innerWidth===420)setTimeout(()=>{
              document.head.insertAdjacentHTML('beforeend','<meta http-equiv="refresh" content="0;url=http://A_META/meta">');
              location.href='http://A_NAV/navigate';
              document.getElementById('lnk').click();
            },100);
          };
          addEventListener('resize',tell); tell();
        }
      }
    }
    check();
    </script></body></html>"##
    .replace("UDP_ADDRESS", &udp_trap.local_addr().unwrap().to_string())
    .replace("A_LINK", &a_link)
    .replace("A_BLANK", &a_blank)
    .replace("A_DETACHED", &a_detached)
    .replace("A_TOP", &a_top)
    .replace("A_PRECONNECT_LH", &a_preconnect_localhost)
    .replace("A_PRECONNECT", &a_preconnect)
    .replace("A_FORM", &a_form)
    .replace("A_IMG", &a_img)
    .replace("A_CSS", &a_css)
    .replace("A_JS", &a_js)
    .replace("A_FRAME", &a_frame)
    .replace("A_WS", &a_ws)
    .replace("A_BEACON", &a_beacon)
    .replace("A_FETCH", &a_fetch)
    .replace("A_NAV", &a_nav)
    .replace("A_META", &a_meta);

    let view = super::Window::open(&html).unwrap();
    // Hiding the window (as macOS Cmd+H does) must not falsely report it as closed.
    view.window.orderOut(None);
    assert!(!view.closed(), "orderOut must not mark preview closed");
    view.window.orderFront(None);
    sealed(&view.web, &a_direct, "window", |width| {
        view.window.setContentSize(NSSize::new(width, 320.));
    });

    // The same page inside a view of someone else's window, which alone sizes it.
    let (window, host) = hosting(mtm);
    let embedded = open_in(&host, &html);
    assert_eq!(subviews(&host), 1);
    sealed(&embedded.web, &a_direct, "embedded", |width| {
        host.setFrameSize(NSSize::new(width, 320.));
    });
    drop(embedded);
    assert_eq!(subviews(&host), 0, "closing must take the web view away");
    paints(&host);
    hands_on_back_and_forward(mtm);
    window.close();
    let mut udp_buf = [0u8; 64];
    let udp_res = udp_trap.recv_from(&mut udp_buf);

    // Closing window via AppKit triggers immediate teardown and marks closed().
    view.window.close();
    assert!(view.closed());
    assert!(
        view.window.contentView().is_none(),
        "WKWebView must detach immediately on window close"
    );
    drop(view);
    let html = r#"<style>button{outline:none!important}</style><main id="items"><button>A</button><button>B</button></main>
    <script>const b=document.querySelectorAll("button")[1];
    addEventListener("load",()=>b.click());
    new ResizeObserver(()=>{
      const cs=getComputedStyle(b);
      const r=b.getBoundingClientRect();
      if(b.style.outline && cs.outlineStyle!=="none" && r.width>0 && r.height>0 && getComputedStyle(document.body).cursor!=="crosshair" && innerWidth!==880)
        top.postMessage({width:innerWidth},"*");
    }).observe(document.body)</script>"#;
    let pick = super::Window::pick(html).unwrap();
    let start = std::time::Instant::now();
    let point = loop {
        if let Some(point) = pick.point() {
            break point;
        }
        assert!(
            start.elapsed().as_secs() < 5,
            "missing point {:?}",
            unsafe { pick.web.title() }
        );
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.03));
    };
    assert_eq!(point.selector, "#items > button:nth-of-type(2)");
    assert_eq!(point.label, "B");
    pick.window.close();
    assert_eq!(pick.point().unwrap().selector, point.selector);
    drop(pick);

    // Untrusted JS in preview HTML must NOT be able to forge a point via direct postMessage.
    let spoof_html = r##"<button id="real">Real</button>
    <script>addEventListener("load",()=>top.postMessage({type:"point",selector:"#real",label:"Spoofed"},"*"));</script>"##;
    let spoof = super::Window::pick(spoof_html).unwrap();
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.4));
    assert!(
        spoof.point().is_none(),
        "untrusted postMessage forged a point!"
    );
    drop(spoof);

    // Direct body child after nested same-tag element must build an anchored body > selector.
    let direct_child_html = r#"<div><button>Nested</button></div><button>Direct</button>
    <script>addEventListener("load",()=>document.querySelectorAll("button")[1].click());</script>"#;
    let direct = super::Window::pick(direct_child_html).unwrap();
    let start = std::time::Instant::now();
    let direct_point = loop {
        if let Some(p) = direct.point() {
            break p;
        }
        assert!(
            start.elapsed().as_secs() < 5,
            "direct body child failed to produce valid selector"
        );
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.03));
    };
    // As the old app says it: from the top of the body, without naming it.
    assert_eq!(direct_point.selector, "button");
    assert_eq!(direct_point.label, "Direct");
    drop(direct);

    // Clicking a link in pick mode must select it without leaking any network request.
    let (a_pick_link, h_pick_link) = make_trap("pick_link");
    let link_html = format!(
        r#"<nav id="nav"><a href="http://{a_pick_link}/pricing"><span>Pricing</span></a></nav>
        <script>addEventListener("load",()=>document.querySelector("span").click());</script>"#
    );
    let link_pick = super::Window::pick(&link_html).unwrap();
    let start = std::time::Instant::now();
    let link_point = loop {
        if let Some(p) = link_pick.point() {
            break p;
        }
        assert!(
            start.elapsed().as_secs() < 5,
            "clicking link child in pick mode was swallowed"
        );
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.03));
    };
    assert_eq!(link_point.selector, "#nav > a > span");
    assert_eq!(link_point.label, "Pricing");
    drop(link_pick);
    assert!(
        h_pick_link.lock().unwrap().is_empty(),
        "pick click on link leaked network request"
    );

    let follow = super::Window::follow(html, &point.selector).unwrap();
    for width in [760., 420.] {
        follow
            .window
            .setContentSize(objc2_foundation::NSSize::new(width, 320.));
        let start = std::time::Instant::now();
        while unsafe { follow.web.title() }.and_then(|v| v.to_string().parse::<usize>().ok())
            != Some(width as usize)
        {
            assert!(
                start.elapsed().as_secs() < 5,
                "missing highlight at {width}"
            );
            NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.03));
        }
        println!("Followed selected button at {width}px");
    }
    assert!(follow.point().is_none());
    assert!(super::Window::follow(html, &"a".repeat(513)).is_none());
    assert!(super::Window::follow(html, "   ").is_none());
    assert!(super::Window::follow(html, "#ok\n").is_none());
    drop(follow);

    preview::verify(mtm);
    let _ = std::fs::remove_dir_all(super::mac::test_rule_store_dir());

    let leaked: Vec<String> = [
        h_link,
        h_blank,
        h_detached,
        h_top,
        h_preconnect,
        h_form,
        h_img,
        h_css,
        h_js,
        h_frame,
        h_ws,
        h_beacon,
        h_fetch,
        h_nav,
        h_meta,
    ]
    .into_iter()
    .flat_map(|h| h.lock().unwrap().clone())
    .collect();
    assert!(leaked.is_empty(), "network requests leaked: {leaked:?}");
    let direct_bytes: Vec<String> = h_direct
        .lock()
        .unwrap()
        .iter()
        .filter(|entry| entry.contains("Ok(\"") && !entry.contains("Ok(\"\")"))
        .cloned()
        .collect();
    assert!(
        direct_bytes.is_empty(),
        "direct loadRequest sent HTTP bytes despite WKNavigationDelegate: {direct_bytes:?}"
    );
    assert_eq!(
        udp_res.unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock,
        "WebRTC UDP packet leaked!"
    );
}
#[cfg(not(target_os = "macos"))]
pub(super) fn verify() {}
