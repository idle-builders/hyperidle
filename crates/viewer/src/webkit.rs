#[cfg(target_os = "macos")]
pub(super) fn verify() {
    if std::env::var_os("HYPERIDLE_TEST_WEBKIT").is_none() {
        return;
    }
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSApplication;
    use objc2_foundation::{NSDate, NSRunLoop, NSString, NSURL, NSURLRequest};
    use objc2_web_kit::WKMediaCaptureState;

    // Non-main thread must return None cleanly without touching AppKit/WebKit.
    assert!(
        std::thread::spawn(|| super::Window::open("<p>worker</p>").is_none())
            .join()
            .unwrap()
    );

    let mtm = MainThreadMarker::new().unwrap();
    let app = NSApplication::sharedApplication(mtm);
    app.finishLaunching();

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
    <meta http-equiv="refresh" content="0;url=http://A_META/meta">
    <link rel="preconnect" href="http://A_PRECONNECT/">
    <link rel="preconnect" href="http://A_PRECONNECT_LH/">
    <link rel="stylesheet" href="http://A_CSS/css">
    </head><body>
    <p id="esc">&quot;"&amp;</iframe></p>
    <button id="add" onclick="this.textContent='2 seats'">Add seat</button>
    <a id="hash" href="#ok" onclick="window.__hashOk=true">in-page</a>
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
      try{document.getElementById('lnk').click()}catch{}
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
            if(innerWidth===420)location.href='http://A_NAV/navigate';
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
    unsafe {
        assert!(!view.web.configuration().websiteDataStore().isPersistent());
        assert_eq!(view.web.microphoneCaptureState(), WKMediaCaptureState::None);
        assert_eq!(view.web.cameraCaptureState(), WKMediaCaptureState::None);
    }

    // Hiding the window (as macOS Cmd+H does) must not falsely report it as closed.
    view.window.orderOut(None);
    assert!(!view.closed(), "orderOut must not mark preview closed");
    view.window.orderFront(None);

    for width in [760., 420.] {
        view.window
            .setContentSize(objc2_foundation::NSSize::new(width, 320.));
        let start = std::time::Instant::now();
        while unsafe { view.web.title() }.and_then(|s| s.to_string().parse::<usize>().ok())
            != Some(width as usize)
        {
            if let Some(t) = unsafe { view.web.title() } {
                let s = t.to_string();
                if s.starts_with("FAIL:") {
                    panic!("security check failed: {s}");
                }
            }
            assert!(
                start.elapsed().as_secs() < 8,
                "no isolated response at {width}, title={:?}",
                unsafe { view.web.title() }.map(|s| s.to_string())
            );
            NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.03));
        }
        println!("Isolated, interactive WebKit at {width}px");
    }

    // Direct host loadRequest must be cancelled by WKNavigationDelegate: URL stays about:blank
    // and zero HTTP request bytes are sent.
    unsafe {
        let url = NSURL::URLWithString(&NSString::from_str(&format!("http://{a_direct}/direct")))
            .unwrap();
        let req = NSURLRequest::requestWithURL(&url);
        let _ = view.web.loadRequest(&req);
    }

    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.5));
    let current_url = unsafe { view.web.URL() }
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string());
    assert_eq!(
        current_url.as_deref(),
        Some("about:blank"),
        "navigation delegate failed to cancel direct loadRequest"
    );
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
