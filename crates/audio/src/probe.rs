use super::*;
use objc2::{MainThreadMarker, msg_send, runtime::AnyObject};
use objc2_foundation::{NSDate, NSRunLoop, NSString, NSURL, NSURLRequest};
use objc2_web_kit::WKMediaCaptureState;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn pump(secs: f64) {
    NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(secs));
}

fn spawn_untrusted_http_trap() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let hits = Arc::new(Mutex::new(Vec::<String>::new()));
    let hits_bg = hits.clone();
    std::thread::spawn(move || {
        while let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
            let mut buf = [0u8; 1024];
            let n = stream.read(&mut buf).unwrap_or(0);
            hits_bg
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..n]).into_owned());
            let body = r#"<!doctype html><script>try{window.webkit.messageHandlers.call.postMessage(JSON.stringify({type:"spoofed"}))}catch{}</script>"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    (addr, hits)
}

fn assert_non_persistent_and_no_real_capture(call: &Call) {
    unsafe {
        assert!(
            !call.web.configuration().websiteDataStore().isPersistent(),
            "audio webview must use non-persistent data store"
        );
        assert_eq!(
            call.web.microphoneCaptureState(),
            WKMediaCaptureState::None,
            "tests must not open real microphone"
        );
        assert_eq!(
            call.web.cameraCaptureState(),
            WKMediaCaptureState::None,
            "audio call must never open camera"
        );
    }
}

fn verify_constraints() {
    // Prove production capture() calls getUserMedia with echoCancellation, noiseSuppression,
    // autoGainControl, and video:false without touching the real microphone.
    let stub = r#"
    media.config={iceServers:[]};
    Object.defineProperty(navigator,"mediaDevices",{
      configurable:true,
      value:{
        getUserMedia:async constraints=>{
          report({type:"constraints",constraints});
          const ctx=new AudioContext();
          const out=ctx.createMediaStreamDestination();
          media.cleanup=()=>ctx.close().catch(()=>{});
          return out.stream;
        }
      }
    });
    "#;
    let page = include_str!("call.html").replace("/*TEST*/", stub);
    let call = Call::create(&page).unwrap();
    assert_non_persistent_and_no_real_capture(&call);
    let start = Instant::now();
    let mut got = None;
    while got.is_none() {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timed out waiting for getUserMedia constraints"
        );
        for ev in call.drain() {
            if ev["type"] == "constraints" {
                got = Some(ev["constraints"].clone());
            }
        }
    }
    let c = got.unwrap();
    assert_eq!(c["video"], json!(false), "video must be false: {c}");
    assert_eq!(
        c["audio"]["echoCancellation"],
        json!(true),
        "echoCancellation must be true: {c}"
    );
    assert_eq!(
        c["audio"]["noiseSuppression"],
        json!(true),
        "noiseSuppression must be true: {c}"
    );
    assert_eq!(
        c["audio"]["autoGainControl"],
        json!(true),
        "autoGainControl must be true: {c}"
    );
    println!("constraints verified");
}

fn verify_untrusted_isolation() {
    let (direct_addr, direct_hits) = spawn_untrusted_http_trap();
    let (js_addr, js_hits) = spawn_untrusted_http_trap();
    let call = Call::synthetic(440).unwrap();
    assert_non_persistent_and_no_real_capture(&call);

    // Wait for initial trusted page to become ready.
    let start = Instant::now();
    let mut is_ready = false;
    while !is_ready {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "isolation ready timeout"
        );
        for ev in call.drain() {
            if ev["type"] == "ready" {
                is_ready = true;
            }
        }
    }

    // Attempt untrusted navigation via direct loadRequest, JS location.href, window.open,
    // and srcdoc iframe trying to post to window.webkit.messageHandlers.call.
    unsafe {
        let url =
            NSURL::URLWithString(&NSString::from_str(&format!("http://{direct_addr}/direct")))
                .unwrap();
        let req = NSURLRequest::requestWithURL(&url);
        let _ = call.web.loadRequest(&req);

        let probe_js = format!(
            r#"(function(){{
                try{{ window.open("http://{js_addr}/open"); }}catch{{}}
                try{{
                    const f = document.createElement("iframe");
                    f.srcdoc = '<script>try{{window.webkit.messageHandlers.call.postMessage(JSON.stringify({{type:"iframe_spoof"}}))}}catch{{}}<\/script>';
                    document.body.appendChild(f);
                }}catch{{}}
                try{{ location.href = "http://{js_addr}/nav"; }}catch{{}}
            }})()"#
        );
        let script = NSString::from_str(&probe_js);
        let _: () = msg_send![
            &*call.web,
            evaluateJavaScript: &*script,
            completionHandler: std::ptr::null::<AnyObject>()
        ];
    }

    let wait = Instant::now();
    while wait.elapsed() < Duration::from_millis(600) {
        pump(0.02);
        for ev in call.drain() {
            let t = ev["type"].as_str().unwrap_or("");
            assert!(
                t != "spoofed" && t != "iframe_spoof",
                "untrusted content reached native handler: {ev}"
            );
        }
    }

    let current_url = unsafe { call.web.URL() }
        .and_then(|u| u.absoluteString())
        .map(|s| s.to_string());
    assert_eq!(
        current_url.as_deref(),
        Some("http://127.0.0.1/"),
        "navigation delegate failed to keep trusted origin"
    );
    // WebKit may open and immediately close a speculative TCP socket on direct loadRequest before
    // decidePolicyForNavigationAction cancels it, so check that zero HTTP bytes were sent.
    let direct_bytes: Vec<String> = direct_hits
        .lock()
        .unwrap()
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    assert!(
        direct_bytes.is_empty(),
        "direct loadRequest sent HTTP bytes despite WKNavigationDelegate: {direct_bytes:?}"
    );
    let js_bytes: Vec<String> = js_hits
        .lock()
        .unwrap()
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    assert!(
        js_bytes.is_empty(),
        "JS navigation/popup sent HTTP bytes: {js_bytes:?}"
    );
    println!("untrusted isolation verified");
}

fn verify_early_commands_and_two_way_audio() {
    let a = Call::synthetic(440).unwrap();
    let b = Call::synthetic(880).unwrap();
    assert_non_persistent_and_no_real_capture(&a);
    assert_non_persistent_and_no_real_capture(&b);

    // Hiding the window (Cmd+H / orderOut) must not mark the call closed.
    a.window.orderOut(None);
    assert!(!a.closed(), "orderOut must not mark call closed");
    a.window.orderFront(None);

    // Issue mute(true) and offer("ben") IMMEDIATELY before didFinishNavigation / ready!
    // Both must be buffered and honored once the page loads.
    a.mute(true);
    a.offer("ben");

    // Also deliver malformed signals immediately before ready.
    b.receive("ada", &json!({"type": "answer", "sdp": null}));
    b.receive("ada", &Value::Null);
    b.receive(
        "ada",
        &json!({"type": "candidate", "candidate": {"candidate": 123}}),
    );
    b.receive("ada", &json!({"__proto__": {"polluted": true}}));

    let mut ended = [false; 2];
    let mut heard = [false; 2];
    let mut early = vec![];
    let mut offered = false;
    let mut phase = 0;
    let start = Instant::now();
    loop {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(25),
            "timeout phase={phase} offered={offered} heard={heard:?} ended={ended:?}"
        );
        for (i, call) in [&a, &b].into_iter().enumerate() {
            let (other, from, to) = if i == 0 {
                (&b, "ada", "ben")
            } else {
                (&a, "ben", "ada")
            };
            for event in call.drain() {
                match event["type"].as_str().unwrap() {
                    "ready" => {}
                    "signal" => {
                        assert_eq!(event["to"], to);
                        if i == 0 && !offered {
                            early.push(event["data"].clone());
                            if early.iter().any(|x| x["type"] == "candidate")
                                && early.iter().any(|x| x["type"] == "offer")
                            {
                                // Deliver candidate BEFORE offer, with a malformed offer in between!
                                early.sort_by_key(|x| x["type"] == "offer");
                                let mut sent_bad = false;
                                for x in early.drain(..) {
                                    if !sent_bad && x["type"] == "offer" {
                                        other.receive(
                                            from,
                                            &json!({"type": "offer", "sdp": {"type": "offer", "sdp": "not-valid-sdp"}}),
                                        );
                                        sent_bad = true;
                                    }
                                    other.receive(from, &x);
                                }
                                offered = true;
                            }
                        } else {
                            other.receive(from, &event["data"]);
                        }
                    }
                    "tone" => {
                        let hz = event["hz"].as_f64().unwrap();
                        let target = match phase {
                            // Phase 0: started muted via early a.mute(true) -> A hears 880, B hears 0
                            0 => {
                                if i == 0 {
                                    880.
                                } else {
                                    0.
                                }
                            }
                            // Phase 1: unmuted -> A hears 880, B hears 440
                            1 => {
                                if i == 0 {
                                    880.
                                } else {
                                    440.
                                }
                            }
                            // Phase 2: malformed offer injected mid-call -> call stays intact!
                            2 => {
                                if i == 0 {
                                    880.
                                } else {
                                    440.
                                }
                            }
                            // Phase 3: muted again -> A hears 880, B hears 0
                            3 => {
                                if i == 0 {
                                    880.
                                } else {
                                    0.
                                }
                            }
                            // Phase 4: unmuted again -> A hears 880, B hears 440
                            _ => {
                                if i == 0 {
                                    880.
                                } else {
                                    440.
                                }
                            }
                        };
                        if (hz - target).abs() < 18. {
                            heard[i] = true;
                        }
                    }
                    "ended" => {
                        assert_eq!(event["clean"], true);
                        ended[i] = true;
                    }
                    other => panic!("unexpected event {other}"),
                }
            }
        }
        if heard == [true, true] {
            println!("two-way audio phase {phase} verified");
            heard = [false; 2];
            match phase {
                0 => a.mute(false),
                1 => {
                    // Inject a malformed offer mid-call; active connection must survive!
                    b.receive(
                        "ada",
                        &json!({"type": "offer", "sdp": {"type": "offer", "sdp": "v=broken"}}),
                    );
                }
                2 => a.mute(true),
                3 => a.mute(false),
                4 => {
                    a.end();
                    b.end();
                }
                _ => {}
            }
            phase += 1;
        }
        if ended == [true, true] {
            assert!(phase >= 5);
            break;
        }
    }
}

fn verify_window_close_stops_audio() {
    let a = Call::synthetic(440).unwrap();
    let b = Call::synthetic(880).unwrap();
    assert_non_persistent_and_no_real_capture(&a);
    assert_non_persistent_and_no_real_capture(&b);

    a.offer("ben");
    let mut heard_both = [false; 2];
    let start = Instant::now();
    while heard_both != [true, true] {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "window-close setup timeout {heard_both:?}"
        );
        for (i, call) in [&a, &b].into_iter().enumerate() {
            let (other, from) = if i == 0 { (&b, "ada") } else { (&a, "ben") };
            for ev in call.drain() {
                match ev["type"].as_str().unwrap() {
                    "signal" => other.receive(from, &ev["data"]),
                    "tone" => {
                        let hz = ev["hz"].as_f64().unwrap();
                        let target = if i == 0 { 880. } else { 440. };
                        if (hz - target).abs() < 18. {
                            heard_both[i] = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Close A's window WITHOUT calling a.end() and WITHOUT dropping a!
    a.window.close();
    assert!(a.closed(), "window close must set closed()");
    assert!(
        a.window.contentView().is_none(),
        "window close must immediately detach WKWebView"
    );

    // B must promptly stop hearing A's 440Hz tone (drop to 0Hz) while `a` is still alive.
    let close_start = Instant::now();
    let mut silent_count = 0;
    while silent_count < 3 {
        pump(0.02);
        assert!(
            close_start.elapsed() < Duration::from_secs(5),
            "closing window did not promptly stop audio to remote peer"
        );
        for ev in b.drain() {
            if ev["type"] == "tone" {
                let hz = ev["hz"].as_f64().unwrap();
                if hz < 18. {
                    silent_count += 1;
                } else {
                    silent_count = 0;
                }
            }
        }
    }
    println!("window close audio stop verified");
    drop(a);
    b.end();
}

fn verify_peer_remove_stops_audio() {
    let a = Call::synthetic(440).unwrap();
    let b = Call::synthetic(880).unwrap();
    a.offer("ben");
    let mut heard_both = [false; 2];
    let start = Instant::now();
    while heard_both != [true, true] {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "peer-remove setup timeout {heard_both:?}"
        );
        for (i, call) in [&a, &b].into_iter().enumerate() {
            let (other, from) = if i == 0 { (&b, "ada") } else { (&a, "ben") };
            for ev in call.drain() {
                match ev["type"].as_str().unwrap() {
                    "signal" => other.receive(from, &ev["data"]),
                    "tone" => {
                        let hz = ev["hz"].as_f64().unwrap();
                        let target = if i == 0 { 880. } else { 440. };
                        if (hz - target).abs() < 18. {
                            heard_both[i] = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    // Remove peer "ada" on B; A must stop hearing B (880 -> 0) and B stops playing A.
    b.remove("ada");
    let rm_start = Instant::now();
    let mut a_silent = 0;
    while a_silent < 3 {
        pump(0.02);
        assert!(
            rm_start.elapsed() < Duration::from_secs(5),
            "remove(peer) did not promptly stop audio"
        );
        for ev in a.drain() {
            if ev["type"] == "tone" {
                let hz = ev["hz"].as_f64().unwrap();
                if hz < 18. {
                    a_silent += 1;
                } else {
                    a_silent = 0;
                }
            }
        }
    }
    println!("peer remove verified");
}

fn verify_on_event() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    // 1. Events queued BEFORE on_event is registered must immediately fire the callback.
    let call = Call::synthetic(440).unwrap();
    assert_non_persistent_and_no_real_capture(&call);
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(600) {
        pump(0.02);
    }
    let pre_queued_wakes = Arc::new(AtomicUsize::new(0));
    let w1 = pre_queued_wakes.clone();
    call.on_event(move || {
        w1.fetch_add(1, Ordering::SeqCst);
    });
    let drained = call.drain();
    assert!(
        drained.iter().any(|e| e["type"] == "ready"),
        "expected ready event to have arrived before on_event registration"
    );
    assert!(
        pre_queued_wakes.load(Ordering::SeqCst) > 0,
        "on_event must wake immediately when events are already queued"
    );

    // 2. Replacing on_event must invoke the newly registered callback, not only the first one.
    let replaced_wakes = Arc::new(AtomicUsize::new(0));
    let w2 = replaced_wakes.clone();
    call.on_event(move || {
        w2.fetch_add(1, Ordering::SeqCst);
    });
    let before_old = pre_queued_wakes.load(Ordering::SeqCst);
    call.end();
    let end_start = Instant::now();
    let mut got_ended = false;
    while !got_ended {
        pump(0.02);
        assert!(
            end_start.elapsed() < Duration::from_secs(5),
            "on_event replacement end timeout"
        );
        if call.drain().iter().any(|e| e["type"] == "ended") {
            got_ended = true;
        }
    }
    assert!(
        replaced_wakes.load(Ordering::SeqCst) > 0,
        "replacing on_event must invoke the new callback"
    );
    assert_eq!(
        pre_queued_wakes.load(Ordering::SeqCst),
        before_old,
        "replaced on_event callback must no longer fire"
    );
    drop(call);

    // 3. windowWillClose must finish tearing down contentView BEFORE invoking on_event,
    // and registering on_event on an already-closed window must fire immediately.
    let call = Call::synthetic(440).unwrap();
    assert_non_persistent_and_no_real_capture(&call);
    let close_woke = Arc::new(AtomicBool::new(false));
    let content_cleared_before_wake = Arc::new(AtomicBool::new(false));
    let close_woke_cb = close_woke.clone();
    let cleared_cb = content_cleared_before_wake.clone();
    let win = call.window.clone();
    call.on_event(move || {
        close_woke_cb.store(true, Ordering::SeqCst);
        if win.contentView().is_none() {
            cleared_cb.store(true, Ordering::SeqCst);
        }
    });
    call.window.close();
    assert!(
        close_woke.load(Ordering::SeqCst),
        "window close must invoke on_event"
    );
    assert!(
        content_cleared_before_wake.load(Ordering::SeqCst),
        "window close must detach WKWebView before invoking on_event"
    );
    let after_close_wakes = Arc::new(AtomicUsize::new(0));
    let w3 = after_close_wakes.clone();
    call.on_event(move || {
        w3.fetch_add(1, Ordering::SeqCst);
    });
    assert_eq!(
        after_close_wakes.load(Ordering::SeqCst),
        1,
        "on_event on an already-closed window must wake immediately"
    );
    println!("on_event verified");
}

pub fn verify() {
    // Non-main thread must return None cleanly without touching AppKit/WebKit.
    assert!(
        std::thread::spawn(|| Call::open().is_none())
            .join()
            .unwrap()
    );

    let app = objc2_app_kit::NSApplication::sharedApplication(MainThreadMarker::new().unwrap());
    app.finishLaunching();

    verify_speech_samples();
    verify_constraints();
    verify_untrusted_isolation();
    verify_early_commands_and_two_way_audio();
    verify_window_close_stops_audio();
    verify_peer_remove_stops_audio();
    verify_on_event();
    if let Ok(port) = std::env::var("HYPERIDLE_TEST_AUDIO_PORT") {
        verify_workspace(port.parse().unwrap());
    }
}

// The fixture uses a disposable local workspace and synthetic tracks only.
fn verify_workspace(port: u16) {
    use hyperidle_connect::huddle::Channel;
    let base = format!("http://127.0.0.1:{port}");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        // The workspace says who is in the call; signals are handed across here.
        let (to_a, heard_a) = tokio::sync::mpsc::unbounded_channel();
        let (to_b, heard_b) = tokio::sync::mpsc::unbounded_channel();
        let mut a = Channel::open(&base, "ada", "ada", "call", None, heard_a)
            .await
            .unwrap();
        let mut b = Channel::open(&base, "ben", "ben", "call", Some(a.id()), heard_b)
            .await
            .unwrap();
        let left = Call::synthetic(440).unwrap();
        let right = Call::synthetic(880).unwrap();
        right.offer("ada");
        let start = Instant::now();
        let mut heard = [false; 2];
        let mut wake_count = 0;
        let (send, recv) = std::sync::mpsc::channel();
        left.on_event(move || {
            let _ = send.send(());
        });
        while heard != [true, true] {
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "signalling timeout {heard:?}"
            );
            pump(0.015);
            wake_count += recv.try_iter().count();
            for (i, window, channel, peer, me, hz) in [
                (0, &left, &mut a, &to_b, "ada", 880.),
                (1, &right, &mut b, &to_a, "ben", 440.),
            ] {
                for e in window.drain() {
                    match e["type"].as_str().unwrap() {
                        "ready" => {}
                        "signal" => {
                            let mut frame = channel
                                .signal(e["to"].as_str().unwrap(), &e["data"])
                                .unwrap();
                            frame["from"] = me.into();
                            peer.send(frame).unwrap();
                        }
                        "tone" => {
                            if (e["hz"].as_f64().unwrap() - hz).abs() < 18. {
                                heard[i] = true
                            }
                        }
                        _ => panic!("unexpected call event"),
                    }
                }
                if let Ok(frame) =
                    tokio::time::timeout(Duration::from_millis(20), channel.next()).await
                {
                    let frame = frame.unwrap().unwrap();
                    if frame["type"] == "signal" {
                        window.receive(frame["from"].as_str().unwrap(), &frame["data"])
                    }
                }
            }
        }
        assert!(wake_count > 0);
        right.end();
        b.leave().await.unwrap();
        left.end();
        a.leave().await.unwrap();
        println!("Real workspace exchanged both synthetic tones and received leave requests");
    });
}

fn decode_base64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            _ => panic!("invalid base64 byte {b}"),
        };
        buf = (buf << 6) | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    out
}

fn tone_energy(pcm_b64: &str, hz: f64) -> f64 {
    let bytes = decode_base64(pcm_b64);
    assert_eq!(bytes.len(), 6400);
    let (mut re, mut im) = (0.0f64, 0.0f64);
    let step = 2.0 * std::f64::consts::PI * hz / 16000.0;
    for (i, chunk) in bytes.chunks_exact(4).enumerate() {
        let s = f32::from_le_bytes(chunk.try_into().unwrap()) as f64;
        let angle = step * i as f64;
        re += s * angle.cos();
        im += s * angle.sin();
    }
    (re * re + im * im).sqrt() / 1600.0
}

fn verify_speech_samples() {
    // 1. Two-way call: A (440 Hz) and B (880 Hz). A's speech samples must contain local 440 Hz
    //    and NOT remote 880 Hz; muting A stops samples while A still hears B; unmute resumes;
    //    transcribe(false) stops samples while two-way audio continues.
    let a = Call::synthetic(440).unwrap();
    let b = Call::synthetic(880).unwrap();
    assert_non_persistent_and_no_real_capture(&a);
    assert_non_persistent_and_no_real_capture(&b);
    a.offer("ben");
    let mut heard = [false; 2];
    let start = Instant::now();
    while heard != [true, true] {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "speech two-way setup timeout {heard:?}"
        );
        for (i, call) in [&a, &b].into_iter().enumerate() {
            let (other, from) = if i == 0 { (&b, "ada") } else { (&a, "ben") };
            for ev in call.drain() {
                match ev["type"].as_str().unwrap() {
                    "signal" => other.receive(from, &ev["data"]),
                    "tone" => {
                        let hz = ev["hz"].as_f64().unwrap();
                        let target = if i == 0 { 880. } else { 440. };
                        if (hz - target).abs() < 18. {
                            heard[i] = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    a.transcribe(true);
    let mut got_local_only = false;
    let until = Instant::now() + Duration::from_secs(6);
    while !got_local_only {
        pump(0.2);
        assert!(
            Instant::now() < until,
            "did not receive 440Hz-only 16kHz local speech samples"
        );
        for e in a.drain() {
            assert_ne!(e["type"], "speech_failed");
            if e["type"] == "samples" {
                let pcm = e["pcm"].as_str().unwrap();
                assert_eq!(pcm.len(), 8536);
                let e440 = tone_energy(pcm, 440.0);
                let e880 = tone_energy(pcm, 880.0);
                if e440 > 0.1 && e880 < e440 * 0.1 {
                    got_local_only = true;
                }
            }
        }
    }

    let drain_samples = |call: &Call| {
        pump(0.45);
        call.drain()
            .into_iter()
            .filter(|e| {
                assert_ne!(e["type"], "speech_failed");
                if e["type"] != "samples" {
                    return false;
                }
                assert_eq!(e["pcm"].as_str().unwrap().len(), 8536);
                true
            })
            .count()
    };
    let wait_tone = |call: &Call, target: f64, expect_no_samples: bool| {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            pump(0.05);
            assert!(
                Instant::now() < deadline,
                "timed out waiting for tone {target}Hz"
            );
            for e in call.drain() {
                assert_ne!(e["type"], "speech_failed");
                if expect_no_samples {
                    assert_ne!(
                        e["type"], "samples",
                        "unexpected samples while speech off/muted"
                    );
                }
                if e["type"] == "tone" && (e["hz"].as_f64().unwrap() - target).abs() < 18. {
                    return;
                }
            }
        }
    };

    a.mute(true);
    let _ = drain_samples(&a);
    assert_eq!(
        drain_samples(&a),
        0,
        "muted call must stop emitting speech samples"
    );
    wait_tone(&a, 880., true);

    a.mute(false);
    let until = Instant::now() + Duration::from_secs(5);
    while drain_samples(&a) == 0 {
        assert!(
            Instant::now() < until,
            "unmuting must resume speech samples"
        );
    }

    a.transcribe(false);
    let _ = drain_samples(&a);
    assert_eq!(
        drain_samples(&a),
        0,
        "transcribe(false) must stop speech samples"
    );
    wait_tone(&a, 880., true);
    wait_tone(&b, 440., true);
    a.end();
    b.end();

    // 2. Speech worklet error must emit speech_failed and leave two-way call audio usable.
    let broken_page = include_str!("call.html").replace(
        "/*TEST*/",
        &format!(
            "{}\nconst origAdd=AudioWorklet.prototype.addModule;AudioWorklet.prototype.addModule=()=>Promise.reject(new Error('boom'));",
            include_str!("tone.inc").replace("FREQ", "440")
        ),
    );
    let a = Call::create(&broken_page).unwrap();
    let b = Call::synthetic(880).unwrap();
    a.transcribe(true);
    a.offer("ben");
    let mut speech_failed = false;
    let mut heard = [false; 2];
    let start = Instant::now();
    while !(speech_failed && heard == [true, true]) {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "speech failure usability timeout speech_failed={speech_failed} heard={heard:?}"
        );
        for (i, call) in [&a, &b].into_iter().enumerate() {
            let (other, from) = if i == 0 { (&b, "ada") } else { (&a, "ben") };
            for ev in call.drain() {
                match ev["type"].as_str().unwrap() {
                    "speech_failed" if i == 0 => speech_failed = true,
                    "ended" | "microphone_failed" => {
                        panic!("speech failure must not end the call: {ev}")
                    }
                    "signal" => other.receive(from, &ev["data"]),
                    "tone" => {
                        let hz = ev["hz"].as_f64().unwrap();
                        let target = if i == 0 { 880. } else { 440. };
                        if (hz - target).abs() < 18. {
                            heard[i] = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    a.end();
    b.end();
    println!(
        "16 kHz local-only speech capture, mute, resume, stop, and failure isolation verified"
    );
}
