use super::*;
use objc2::{MainThreadMarker, MainThreadOnly, msg_send, rc::Retained, runtime::AnyObject};
use objc2_app_kit::{NSBackingStoreType, NSWindow, NSWindowOcclusionState, NSWindowStyleMask};
use objc2_foundation::{NSDate, NSPoint, NSRect, NSRunLoop, NSSize, NSString, NSURL, NSURLRequest};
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

    // Issue mute(true) and offer("ben") IMMEDIATELY before didFinishNavigation / ready!
    // Both must be buffered and honored once the page loads.
    a.mute(true);
    b.roster(&[("ada", false)]);
    a.roster(&[("ben", true)]);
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

fn verify_dropping_stops_audio() {
    let a = Call::synthetic(440).unwrap();
    let b = Call::synthetic(880).unwrap();
    assert_non_persistent_and_no_real_capture(&a);
    assert_non_persistent_and_no_real_capture(&b);

    b.roster(&[("ada", false)]);
    a.roster(&[("ben", true)]);
    a.offer("ben");
    let mut heard_both = [false; 2];
    let start = Instant::now();
    while heard_both != [true, true] {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "drop setup timeout {heard_both:?}"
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

    drop(a);
    let dropped = Instant::now();
    let mut silent_count = 0;
    while silent_count < 3 {
        pump(0.02);
        assert!(
            dropped.elapsed() < Duration::from_secs(10),
            "dropping the call did not stop its sound at the other end"
        );
        for ev in b.drain() {
            if ev["type"] == "tone" {
                if ev["hz"].as_f64().unwrap() < 18. {
                    silent_count += 1;
                } else {
                    silent_count = 0;
                }
            }
        }
    }
    println!("drop stops audio verified");
    b.end();
}

fn verify_peer_remove_stops_audio() {
    let a = Call::synthetic(440).unwrap();
    let b = Call::synthetic(880).unwrap();
    b.roster(&[("ada", false)]);
    a.roster(&[("ben", true)]);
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

fn verify_waiting_candidates() {
    let script = include_str!("tone.inc").replace("FREQ", "440")
        + r#"
        window.checkQueue=()=>chains.get("late").then(()=>{
          const kept=waiting.get("late").length;
          dispatchCall({op:"remove",peer:"late"});
          report({type:"kept",count:kept});
          report({type:"signal",data:{type:"offer",sdp:"x".repeat(70000)},count:waiting.size});
          finish();
          report({type:"remaining",count:waiting.size});
        });"#;
    let page = include_str!("call.html").replace("/*TEST*/", &script);
    let call = Call::create(&page).unwrap();
    until("ready", &[&call], |_, event| event["type"] == "ready");
    run(
        &call,
        r#"for(let i=0;i<300;i++) dispatchCall({op:"signal",peer:"late",data:{type:"candidate",candidate:{candidate:""}}});
        checkQueue()"#,
    );
    let mut received = false;
    until("candidate queue cleared", &[&call], |_, event| {
        if event["type"] == "kept" {
            assert_eq!(event["count"], 64);
        }
        if event["type"] == "signal" {
            assert_eq!(event["count"], 0);
            assert_eq!(event["data"]["sdp"].as_str().unwrap().len(), 70000);
            received = true;
        }
        if event["type"] == "remaining" {
            assert_eq!(event["count"], 0);
            assert!(received);
            return true;
        }
        false
    });
}

fn verify_on_event() {
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    println!("on_event verified");
}

/// Waits for events until `done` says so; every event goes past it.
fn until(what: &str, calls: &[&Call], mut done: impl FnMut(usize, &Value) -> bool) {
    let start = Instant::now();
    loop {
        pump(0.02);
        assert!(start.elapsed() < Duration::from_secs(20), "never: {what}");
        for (i, call) in calls.iter().enumerate() {
            for event in call.drain() {
                if done(i, &event) {
                    return;
                }
            }
        }
    }
}

/// A call page whose microphone opens or fails only when `window.grant()`/`rejectMic()` says so.
fn asking_page() -> String {
    let ask = include_str!("tone.inc").replace("FREQ", "440")
        + "const open=media.capture;media.capture=()=>new Promise((done,fail)=>{window.grant=async()=>done(await open());window.rejectMic=()=>{fail(new DOMException('Permission denied','NotAllowedError'));setTimeout(()=>report({type:'settled'}),250)};window.late=()=>{const s=new AudioContext().createMediaStreamDestination().stream;done(s);setTimeout(()=>report({type:'tracks',ended:s.getTracks().every(t=>t.readyState==='ended')}),300)};report({type:'asking'})});";
    include_str!("call.html").replace("/*TEST*/", &ask)
}

fn run(call: &Call, script: &str) {
    // A page can speak before it has loaded. Until then what the call is told waits its turn, and a
    // script run past it would get there first.
    let start = Instant::now();
    while !call.loaded() {
        pump(0.02);
        assert!(start.elapsed() < Duration::from_secs(20), "never loaded");
    }
    let script = NSString::from_str(script);
    unsafe {
        let _: () = msg_send![
            &*call.web,
            evaluateJavaScript: &*script,
            completionHandler: std::ptr::null::<AnyObject>()
        ];
    }
}

/// huddle-call.ts: a microphone granted after the call ended is closed, and no offer goes out.
fn verify_end_while_asking() {
    let call = Call::create(&asking_page()).unwrap();
    until("asking", &[&call], |_, e| e["type"] == "asking");
    call.roster(&[("ben", true)]);
    call.offer("ben");
    call.transcribe(true);
    call.end();
    run(&call, "late()");
    until("tracks closed", &[&call], |_, e| {
        assert!(
            !["signal", "ready", "samples"].contains(&e["type"].as_str().unwrap()),
            "after the end: {e}"
        );
        if e["type"] == "tracks" {
            assert_eq!(e["ended"], true);
        }
        e["type"] == "tracks"
    });
    println!("end while asking verified");
}

/// huddle-call.ts: a call that ends while the speech worklet loads closes its audio context and
/// sends no sound.
fn verify_end_while_the_worklet_loads() {
    let gate = include_str!("tone.inc").replace("FREQ", "440")
        + "AudioWorklet.prototype.addModule=()=>new Promise(done=>{window.load=()=>{done();setTimeout(()=>report({type:'loaded'}),300)};report({type:'loading'})});const close=AudioContext.prototype.close;AudioContext.prototype.close=function(){report({type:'closed',rate:this.sampleRate});return close.call(this)};";
    let call = Call::create(&include_str!("call.html").replace("/*TEST*/", &gate)).unwrap();
    until("ready", &[&call], |_, e| e["type"] == "ready");
    call.transcribe(true);
    until("loading", &[&call], |_, e| e["type"] == "loading");
    call.end();
    run(&call, "load()");
    let mut closed = false;
    until("loaded", &[&call], |_, e| {
        assert!(
            !["samples", "speech_failed"].contains(&e["type"].as_str().unwrap()),
            "after the end: {e}"
        );
        closed |= e["type"] == "closed" && e["rate"] == 16000;
        e["type"] == "loaded"
    });
    assert!(closed, "the speech context is closed");
    println!("end while the worklet loads verified");
}

/// huddle-call.ts: a previous call's mic rejection after end leaves a replacement call alone.
fn verify_reject_after_end_leaves_replacement_alone() {
    let first = Call::create(&asking_page()).unwrap();
    until("asking", &[&first], |_, e| e["type"] == "asking");
    first.end();
    let replacement = Call::synthetic(440).unwrap();
    until("replacement ready", &[&replacement], |_, e| {
        e["type"] == "ready"
    });
    run(&first, "rejectMic()");
    until("settled", &[&first, &replacement], |i, e| {
        if i == 0 {
            assert_ne!(
                e["type"], "microphone_failed",
                "ended call must not report late mic rejection"
            );
            e["type"] == "settled"
        } else {
            assert_ne!(e["type"], "ended", "replacement call must stay alive");
            false
        }
    });
    println!("reject after end leaves replacement alone verified");
}

/// huddle-call.ts: an offer whose createOffer finishes after end never sets local description or
/// sends a signal.
fn verify_offer_completed_after_end() {
    let stub = include_str!("tone.inc").replace("FREQ", "440")
        + "const origCreate=RTCPeerConnection.prototype.createOffer;const origSet=RTCPeerConnection.prototype.setLocalDescription;let setCount=0;RTCPeerConnection.prototype.setLocalDescription=function(d){setCount++;return origSet.call(this,d)};RTCPeerConnection.prototype.createOffer=function(){return new Promise(done=>{window.finishOffer=()=>{done({type:'offer',sdp:'v=0'});setTimeout(()=>report({type:'offer_done',setCount}),250)};report({type:'creating_offer'})})};";
    let call = Call::create(&include_str!("call.html").replace("/*TEST*/", &stub)).unwrap();
    until("ready", &[&call], |_, e| e["type"] == "ready");
    call.roster(&[("ben", true)]);
    call.offer("ben");
    until("creating offer", &[&call], |_, e| {
        e["type"] == "creating_offer"
    });
    call.end();
    run(&call, "finishOffer()");
    until("offer done", &[&call], |_, e| {
        assert_ne!(
            e["type"], "signal",
            "must not send offer completed after hangup"
        );
        if e["type"] == "offer_done" {
            assert_eq!(
                e["setCount"], 0,
                "must not call setLocalDescription after hangup"
            );
            true
        } else {
            false
        }
    });
    println!("offer completed after end verified");
}

/// huddle-call.ts: an offer that came while macOS asked is answered once the microphone opens,
/// and offering to already-joined peers on `ready` does not send a duplicate offer over it.
fn verify_offer_while_asking() {
    let asking = Call::create(&asking_page()).unwrap();
    let other = Call::synthetic(880).unwrap();
    until("asking", &[&asking], |_, e| e["type"] == "asking");
    asking.roster(&[("ben", true)]);
    other.roster(&[("ada", false)]);
    other.offer("ada");
    let mut offered = false;
    until("the offer", &[&other], |_, e| {
        if e["type"] == "signal" {
            asking.receive("ben", &e["data"]);
            offered |= e["data"]["type"] == "offer";
        }
        offered
    });
    run(&asking, "grant()");
    let mut sent_offer = false;
    let mut answered = false;
    let mut heard = false;
    until("the answer and its sound", &[&asking, &other], |i, e| {
        if i == 0 && e["type"] == "ready" && !sent_offer {
            sent_offer = true;
            asking.offer("ben");
        }
        if e["type"] == "signal" {
            let data = &e["data"];
            if i == 0 {
                assert_ne!(data["type"], "offer", "offered over an offer");
                answered |= data["type"] == "answer";
                other.receive("ada", data);
            } else {
                asking.receive("ben", data);
            }
        }
        heard |= i == 1 && e["type"] == "tone" && (e["hz"].as_f64().unwrap() - 440.).abs() < 18.;
        sent_offer && answered && heard
    });
    println!("offer while asking verified");
}

fn verify_refused() {
    let call = Call::create(&crate::test_page("refused")).unwrap();
    until("refused", &[&call], |_, e| {
        assert_ne!(e["type"], "ready");
        if e["type"] == "microphone_failed" {
            assert_eq!(e["name"], "NotAllowedError");
            assert_eq!(e["message"], "Permission denied");
        }
        e["type"] == "microphone_failed"
    });
    println!("refused microphone verified");
}

const PEOPLE: [(&str, u32); 3] = [("ada", 440), ("ben", 880), ("cid", 1320)];
/// Repair times short enough to try many cases; `None` keeps the page's own.
const QUICK: Option<(u32, u32)> = Some((200, 2000));

/// Call pages that hear of each other as the app and the server would tell them.
struct Mesh {
    calls: Vec<Call>,
    /// Every setup message said so far: from, to and what.
    said: Vec<(usize, usize, Value)>,
    /// Whether a message is lost on its way.
    lose: Box<dyn FnMut(usize, usize, &Value) -> bool>,
    /// When each page last heard each tone, and the longest it went without since `steady`.
    heard: [[Option<Instant>; 3]; 3],
    gap: Duration,
    silent: [usize; 3],
    /// What each page's meters said, tone or not.
    reports: [usize; 3],
}

impl Mesh {
    fn page(hz: u32, times: Option<(u32, u32)>) -> String {
        let mut test = include_str!("tone.inc").replace("FREQ", &hz.to_string());
        test += "window.cut=id=>peers.get(id)?.pc.close();";
        if let Some((every, after)) = times {
            test += &format!("media.repair={{every:{every},after:{after}}};");
        }
        include_str!("call.html").replace("/*TEST*/", &test)
    }

    /// `count` people who join one after the other, each offering to those already in.
    fn new(
        count: usize,
        times: Option<(u32, u32)>,
        lose: impl FnMut(usize, usize, &Value) -> bool + 'static,
    ) -> Self {
        let calls: Vec<Call> = PEOPLE[..count]
            .iter()
            .map(|(_, hz)| Call::create(&Self::page(*hz, times)).unwrap())
            .collect();
        let mesh = Self::around(calls, lose);
        for (i, call) in mesh.calls.iter().enumerate() {
            mesh.tell(i);
            for (earlier, _) in &PEOPLE[..i] {
                call.offer(earlier);
            }
        }
        mesh
    }

    fn around(calls: Vec<Call>, lose: impl FnMut(usize, usize, &Value) -> bool + 'static) -> Self {
        Self {
            calls,
            said: vec![],
            lose: Box::new(lose),
            heard: Default::default(),
            gap: Duration::ZERO,
            silent: [0; 3],
            reports: [0; 3],
        }
    }

    fn tell(&self, i: usize) {
        let me = PEOPLE[i].0;
        let others: Vec<(&str, bool)> = PEOPLE[..self.calls.len()]
            .iter()
            .filter(|(id, _)| *id != me)
            .map(|(id, _)| (*id, me < *id))
            .collect();
        self.calls[i].roster(&others);
    }

    fn step(&mut self) {
        pump(0.02);
        for i in 0..self.calls.len() {
            for event in self.calls[i].drain() {
                match event["type"].as_str().unwrap() {
                    "signal" => {
                        let to = PEOPLE.iter().position(|p| p.0 == event["to"]).unwrap();
                        let data = event["data"].clone();
                        self.said.push((i, to, data.clone()));
                        if !(self.lose)(i, to, &data) {
                            self.calls[to].receive(PEOPLE[i].0, &data);
                        }
                    }
                    "tone" => {
                        let hz = event["hz"].as_f64().unwrap();
                        self.reports[i] += 1;
                        if hz < 18. {
                            self.silent[i] += 1;
                        }
                        let tone = PEOPLE.iter().position(|p| (hz - p.1 as f64).abs() < 18.);
                        if let Some(tone) = tone {
                            let now = Instant::now();
                            if let Some(before) = self.heard[i][tone].replace(now) {
                                self.gap = self.gap.max(now - before);
                            }
                        }
                    }
                    "ready" => {}
                    other => panic!("unexpected event {other}"),
                }
            }
        }
    }

    fn run_for(&mut self, time: Duration) {
        let start = Instant::now();
        while start.elapsed() < time {
            self.step();
        }
    }

    /// Waits until everyone hears everyone afresh, and says how long that took.
    fn sound(&mut self, what: &str, limit: Duration) -> Duration {
        self.heard = Default::default();
        let start = Instant::now();
        let count = self.calls.len();
        while !(0..count).all(|i| (0..count).all(|j| i == j || self.heard[i][j].is_some())) {
            assert!(
                start.elapsed() < limit,
                "no sound: {what}: {:?} {:?}",
                self.heard,
                self.said
                    .iter()
                    .map(|s| (s.0, s.2["type"].clone()))
                    .collect::<Vec<_>>()
            );
            self.step();
        }
        start.elapsed()
    }

    /// Which messages of `kind` each sent from `from` on, as `from` indexes.
    fn sent(&self, from: usize, kind: &str) -> Vec<usize> {
        self.said[from..]
            .iter()
            .filter(|s| s.2["type"] == kind)
            .map(|s| s.0)
            .collect()
    }

    fn cut(&self, on: usize, other: usize) {
        run(&self.calls[on], &format!("cut('{}')", PEOPLE[other].0));
    }
}

/// Sound goes on while no setup message gets through, and working links are left alone.
fn verify_healthy_links_are_left_alone() {
    let cut = std::rc::Rc::new(std::cell::Cell::new(false));
    let lost = cut.clone();
    let mut mesh = Mesh::new(2, None, move |_, _, _| lost.get());
    mesh.sound("setup", Duration::from_secs(20));
    mesh.run_for(Duration::from_secs(1));
    let before = mesh.said.len();
    let offer = mesh.said.iter().find(|s| s.2["type"] == "offer").unwrap();
    mesh.calls[offer.1].receive(PEOPLE[offer.0].0, &offer.2);
    cut.set(true);
    mesh.gap = Duration::ZERO;
    mesh.silent = [0; 3];
    mesh.run_for(Duration::from_secs(20));
    cut.set(false);
    mesh.run_for(Duration::from_secs(3));
    assert!(mesh.sent(before, "answer").is_empty());
    for (i, j) in [(0, 1), (1, 0)] {
        assert!(mesh.heard[i][j].unwrap().elapsed() < Duration::from_millis(1500));
    }
    assert!(mesh.gap < Duration::from_millis(1500), "gap {:?}", mesh.gap);
    assert_eq!(mesh.silent, [0; 3]);
    assert!(mesh.sent(before, "offer").is_empty() && mesh.sent(before, "repair").is_empty());
    println!(
        "healthy links left alone over 20s, longest gap {:?}",
        mesh.gap
    );
}

/// Each setup message lost once, with the page's own repair times.
fn verify_each_lost_message_is_made_good() {
    let lose_nth = |kind: &'static str, nth: usize| {
        let mut seen = 0;
        move |_: usize, _: usize, data: &Value| {
            let hit = data["type"] == kind && seen == nth;
            seen += usize::from(data["type"] == kind);
            hit
        }
    };
    let mut clean = Mesh::new(2, None, |_, _, _| false);
    clean.sound("setup", Duration::from_secs(20));
    clean.run_for(Duration::from_secs(1));
    let candidates = clean.sent(0, "candidate").len();
    drop(clean);
    let cases = [("offer", 0), ("answer", 0)]
        .into_iter()
        .chain((0..candidates).map(|n| ("candidate", n)));
    for (kind, nth) in cases {
        let mut mesh = Mesh::new(2, None, lose_nth(kind, nth));
        let took = mesh.sound(kind, Duration::from_secs(25));
        println!("lost {kind} {nth}: sound both ways after {took:?}");
    }
}

fn verify_broken_links_are_repaired() {
    let again = Duration::from_secs(12);
    // Closed on the side that offers, on the side that asks, and on both at once.
    for sides in [&[0][..], &[1], &[0, 1]] {
        let mut mesh = Mesh::new(2, QUICK, |_, _, _| false);
        mesh.sound("setup", Duration::from_secs(20));
        let before = mesh.said.len();
        for &side in sides {
            mesh.cut(side, 1 - side);
        }
        mesh.run_for(Duration::from_millis(300));
        let took = mesh.sound("repair", again);
        mesh.run_for(Duration::from_secs(5));
        assert_eq!(mesh.sent(before, "offer"), [0], "closed on {sides:?}");
        println!("closed on {sides:?}: sound again after {took:?}");
    }

    // The first request for repair is lost.
    let lose = std::rc::Rc::new(std::cell::Cell::new(false));
    let armed = lose.clone();
    let mut mesh = Mesh::new(2, QUICK, move |_, _, data| {
        data["type"] == "repair" && armed.replace(false)
    });
    mesh.sound("setup", Duration::from_secs(20));
    lose.set(true);
    mesh.cut(1, 0);
    mesh.run_for(Duration::from_millis(300));
    println!(
        "lost repair: sound again after {:?}",
        mesh.sound("lost repair", again)
    );

    // Three people: one's first offer is lost and another link closes.
    let mut first = true;
    let mut mesh = Mesh::new(3, QUICK, move |from, to, data| {
        from == 2 && to == 1 && data["type"] == "offer" && std::mem::take(&mut first)
    });
    let took = mesh.sound("three", again);
    mesh.cut(2, 0);
    mesh.run_for(Duration::from_millis(300));
    println!(
        "three people: {took:?}, then {:?}",
        mesh.sound("three again", again)
    );
}

/// An answer to an attempt that was given up, arriving while a newer one waits for its own.
fn verify_a_late_answer_changes_nothing() {
    let hold = std::rc::Rc::new(std::cell::Cell::new(false));
    let held = std::rc::Rc::new(std::cell::RefCell::new(None));
    let (armed, keep) = (hold.clone(), held.clone());
    let mut mesh = Mesh::new(2, QUICK, move |_, _, data| {
        let hit = data["type"] == "answer" && armed.replace(false);
        if hit {
            *keep.borrow_mut() = Some(data.clone());
        }
        hit
    });
    mesh.sound("setup", Duration::from_secs(20));
    mesh.cut(0, 1);
    mesh.run_for(Duration::from_millis(300));
    mesh.sound("first repair", Duration::from_secs(12));
    let old = mesh
        .said
        .iter()
        .rfind(|s| s.2["type"] == "answer")
        .unwrap()
        .2
        .clone();
    let before = mesh.said.len();
    hold.set(true);
    mesh.cut(0, 1);
    let start = Instant::now();
    while held.borrow().is_none() {
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "never offered again"
        );
        mesh.step();
    }
    mesh.calls[0].receive("ben", &old);
    mesh.calls[0].receive("ben", &held.borrow_mut().take().unwrap());
    mesh.sound("after the late answer", Duration::from_secs(12));
    mesh.run_for(Duration::from_secs(5));
    assert_eq!(mesh.sent(before, "offer"), [0]);
    println!("late answer verified");
}

fn verify_mute_stays_through_a_repair() {
    let mut mesh = Mesh::new(2, QUICK, |_, _, _| false);
    mesh.sound("setup", Duration::from_secs(20));
    mesh.calls[0].mute(true);
    mesh.cut(0, 1);
    mesh.run_for(Duration::from_secs(5));
    mesh.heard = Default::default();
    mesh.reports = [0; 3];
    mesh.run_for(Duration::from_secs(2));
    assert!(mesh.heard[0][1].is_some(), "the muted one still hears");
    assert!(mesh.heard[1][0].is_none(), "heard though muted");
    // The meter of the new link is there and hears no tone.
    // macOS may slow a page's timers to once a second.
    assert!(mesh.reports[1] > 0, "nothing measured: {:?}", mesh.reports);
    mesh.calls[0].mute(false);
    mesh.sound("unmuted", Duration::from_secs(5));
    println!("mute through a repair verified");
}

/// Offers repeated to someone whose microphone is not open yet are answered once.
fn verify_offers_wait_for_the_microphone() {
    let calls = vec![
        Call::create(&Mesh::page(440, QUICK)).unwrap(),
        Call::create(
            &asking_page()
                .replace("frequency.value=440", "frequency.value=880")
                .replace(
                    "media.capture=()=>new",
                    "media.repair={every:200,after:2000};media.capture=()=>new",
                ),
        )
        .unwrap(),
    ];
    until("asking", &[&calls[1]], |_, e| e["type"] == "asking");
    let mut mesh = Mesh::around(calls, |_, _, _| false);
    mesh.tell(0);
    mesh.tell(1);
    mesh.calls[0].offer("ben");
    mesh.run_for(Duration::from_secs(7));
    assert!(mesh.sent(0, "offer").len() >= 3 && mesh.said.iter().all(|s| s.0 == 0));
    run(&mesh.calls[1], "grant()");
    mesh.sound("after the microphone opened", Duration::from_secs(10));
    assert_eq!(mesh.sent(0, "answer"), [1]);
    println!("offers while asking verified");
}

/// The window every call here sits in, as in the app's. Nobody at the Mac sees it, and it takes no focus.
pub(crate) fn window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    let rect = NSRect::new(NSPoint::new(0., 0.), NSSize::new(200., 100.));
    let window = unsafe {
        let window = NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            NSWindowStyleMask::Titled,
            NSBackingStoreType::Buffered,
            false,
        );
        window.setReleasedWhenClosed(false);
        window
    };
    window.setAlphaValue(0.);
    window.setIgnoresMouseEvents(true);
    window.orderBack(None);
    window
}

/// The page shows nothing and counts as on screen when the window does, and its sound goes on
/// when the window is put away.
fn verify_in_the_apps_window(window: &NSWindow) {
    let page = |hz: &str| {
        include_str!("call.html").replace(
            "/*TEST*/",
            &(include_str!("tone.inc").replace("FREQ", hz)
                + "setInterval(()=>report({type:'seen',state:document.visibilityState}),100);"),
        )
    };
    let a = Call::create(&page("440")).unwrap();
    let b = Call::create(&page("880")).unwrap();
    for call in [&a, &b] {
        assert_eq!(call.web.window().as_deref(), Some(window));
        assert!(!call.web.isHiddenOrHasHiddenAncestor());
    }
    assert_eq!(a.host.alphaValue(), 0.);
    assert_eq!(a.web.alphaValue(), 0.);
    // Hidden host must never take clicks, keyboard focus, or accessibility focus.
    unsafe {
        let hit: Option<Retained<objc2_app_kit::NSView>> =
            msg_send![&*a.host, hitTest: NSPoint::new(0., 0.)];
        assert!(hit.is_none(), "hidden call host must reject hitTest");
        let accepts: bool = msg_send![&*a.host, acceptsFirstResponder];
        let key_view: bool = msg_send![&*a.host, canBecomeKeyView];
        let a11y_el: bool = msg_send![&*a.host, isAccessibilityElement];
        let a11y_ignored: bool = msg_send![&*a.host, accessibilityIsIgnored];
        let a11y_children: Retained<objc2_foundation::NSArray<objc2_foundation::NSObject>> =
            msg_send![&*a.host, accessibilityChildren];
        let a11y_hit: Option<Retained<objc2_foundation::NSObject>> =
            msg_send![&*a.host, accessibilityHitTest: NSPoint::new(0., 0.)];
        assert!(!accepts, "hidden call host must not accept first responder");
        assert!(!key_view, "hidden call host must not become key view");
        assert!(
            !a11y_el,
            "hidden call host must not be an accessibility element"
        );
        assert!(
            a11y_ignored,
            "hidden call host must be accessibility ignored"
        );
        assert!(
            a11y_children.is_empty(),
            "hidden call host must hide a11y children"
        );
        assert!(
            a11y_hit.is_none(),
            "hidden call host must reject a11y hit test"
        );
    }
    // A window ordered on screen can still be completely covered. WebKit checks both.
    let mut shown = false;
    until("the window's own visibility", &[&a], |_, e| {
        if e["type"] != "seen" || !window.isVisible() {
            return false;
        }
        shown = window
            .occlusionState()
            .contains(NSWindowOcclusionState::Visible);
        e["state"] == if shown { "visible" } else { "hidden" }
    });
    println!("window shown by macOS: {shown}");
    // Playback keeps WebKit awake by itself. A call waiting alone must also stay awake.
    window.orderOut(None);
    let waiting = Instant::now();
    until("waiting for a peer while hidden", &[&a], |_, e| {
        e["type"] == "seen"
            && e["state"] == "hidden"
            && waiting.elapsed() >= Duration::from_secs(12)
    });
    window.orderBack(None);
    let flow = |what: &str| {
        let mut heard = [false; 2];
        until(what, &[&a, &b], |i, e| {
            if e["type"] == "signal" {
                let (other, from) = if i == 0 { (&b, "ada") } else { (&a, "ben") };
                other.receive(from, &e["data"]);
            }
            let target = if i == 0 { 880. } else { 440. };
            if e["type"] == "tone" && (e["hz"].as_f64().unwrap() - target).abs() < 18. {
                heard[i] = true;
            }
            heard == [true, true]
        });
    };
    b.roster(&[("ada", false)]);
    a.roster(&[("ben", true)]);
    a.offer("ben");
    flow("sound in the window");
    window.orderOut(None);
    pump(1.);
    a.drain();
    b.drain();
    // macOS stops a hidden page within seconds unless it is told not to.
    let put_away = Instant::now();
    while put_away.elapsed() < Duration::from_secs(20) {
        flow("sound with the window put away");
    }
    println!("app window verified");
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

    let mtm = MainThreadMarker::new().unwrap();
    assert!(Call::open().is_none(), "no window, no call");
    let window = window(mtm);
    verify_speech_samples();
    verify_constraints();
    verify_waiting_candidates();
    verify_untrusted_isolation();
    verify_early_commands_and_two_way_audio();
    verify_dropping_stops_audio();
    verify_end_while_asking();
    verify_reject_after_end_leaves_replacement_alone();
    verify_offer_completed_after_end();
    verify_end_while_the_worklet_loads();
    verify_offer_while_asking();
    verify_refused();
    verify_peer_remove_stops_audio();
    verify_on_event();
    verify_healthy_links_are_left_alone();
    verify_each_lost_message_is_made_good();
    verify_broken_links_are_repaired();
    verify_a_late_answer_changes_nothing();
    verify_mute_stays_through_a_repair();
    verify_offers_wait_for_the_microphone();
    verify_only_the_roster_gets_links();
    verify_early_signal_flood_keeps_mute_and_rejects_markless_offers();
    verify_in_the_apps_window(&window);
    window.close();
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
    //    and NOT remote 880 Hz; muting A silences the samples while A still hears B; unmute brings the tone back;
    //    transcribe(false) stops samples while two-way audio continues.
    let a = Call::synthetic(440).unwrap();
    let b = Call::synthetic(880).unwrap();
    assert_non_persistent_and_no_real_capture(&a);
    assert_non_persistent_and_no_real_capture(&b);
    b.roster(&[("ada", false)]);
    a.roster(&[("ben", true)]);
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
    let deadline = Instant::now() + Duration::from_secs(6);
    while !got_local_only {
        pump(0.2);
        assert!(
            Instant::now() < deadline,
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
                    assert_ne!(e["type"], "samples", "unexpected samples while speech off");
                }
                if e["type"] == "tone" && (e["hz"].as_f64().unwrap() - target).abs() < 18. {
                    return;
                }
            }
        }
    };

    // huddle-call.ts: a muted track sends silence on, so a sentence cut off by Mute still ends.
    a.mute(true);
    let _ = drain_samples(&a);
    pump(0.45);
    let muted: Vec<f64> = a
        .drain()
        .iter()
        .filter(|e| e["type"] == "samples")
        .map(|e| tone_energy(e["pcm"].as_str().unwrap(), 440.0))
        .collect();
    assert!(
        !muted.is_empty() && muted.iter().all(|energy| *energy < 0.001),
        "a muted call must send silence to the speech helper: {muted:?}"
    );
    wait_tone(&a, 880., false);

    a.mute(false);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        pump(0.1);
        assert!(
            Instant::now() < deadline,
            "unmuting must bring the sound back"
        );
        let heard = |e: &Value| {
            e["type"] == "samples" && tone_energy(e["pcm"].as_str().unwrap(), 440.0) > 0.1
        };
        if a.drain().iter().any(heard) {
            break;
        }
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

    // Restart speech while muted, then unmute before the new worklet is ready.
    a.mute(true);
    a.transcribe(true);
    a.mute(false);
    until("sound after restarting speech", &[&a], |_, e| {
        assert_ne!(e["type"], "speech_failed");
        e["type"] == "samples" && tone_energy(e["pcm"].as_str().unwrap(), 440.) > 0.1
    });
    a.mute(true);
    a.end();
    until("left while muted", &[&a], |_, e| {
        if e["type"] == "ended" {
            assert_eq!(e["clean"], true);
            return true;
        }
        false
    });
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
    b.roster(&[("ada", false)]);
    a.roster(&[("ben", true)]);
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

/// Only whom the roster names has a link: who came and left between two readings hears nothing.
fn verify_only_the_roster_gets_links() {
    let page = |hz: u32| {
        let mut s = include_str!("tone.inc").replace("FREQ", &hz.to_string());
        s += "window.stats=()=>report({type:'stats',peers:peers.size,waitingBytes:[...waiting.values()].reduce((a,q)=>a+JSON.stringify(q).length,0)});";
        include_str!("call.html").replace("/*TEST*/", &s)
    };
    let ada = Call::create(&page(440)).unwrap();
    let eve = Call::create(&page(880)).unwrap();
    assert_non_persistent_and_no_real_capture(&ada);
    assert_non_persistent_and_no_real_capture(&eve);
    ada.roster(&[("bob", true), ("eve", false)]);
    eve.roster(&[("ada", true)]);
    eve.offer("ada");
    let mut eve_heard = false;
    let mut sample_offer = Value::Null;
    let start = Instant::now();
    while !(eve_heard && !sample_offer.is_null()) {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "eve setup timeout"
        );
        for ev in ada.drain() {
            if ev["type"] == "signal" {
                eve.receive("ada", &ev["data"]);
            }
        }
        for ev in eve.drain() {
            if ev["type"] == "signal" {
                if ev["data"]["type"] == "offer" {
                    sample_offer = ev["data"].clone();
                }
                ada.receive("eve", &ev["data"]);
            } else if ev["type"] == "tone" && (ev["hz"].as_f64().unwrap() - 440.).abs() < 18. {
                eve_heard = true;
            }
        }
    }
    // A roster that omits Eve must immediately cut Eve's audio.
    ada.roster(&[("bob", true)]);
    let mut silent = 0;
    let cut = Instant::now();
    while silent < 3 {
        pump(0.02);
        assert!(
            cut.elapsed() < Duration::from_secs(5),
            "unlisted peer kept hearing audio after roster update"
        );
        for ev in eve.drain() {
            if ev["type"] == "tone" {
                if ev["hz"].as_f64().unwrap() < 18. {
                    silent += 1;
                } else {
                    silent = 0;
                }
            }
        }
    }
    // Nobody gets a link whom the roster does not name, and candidates full of junk are dropped.
    ada.offer("eve");
    let junk = "J".repeat(64_000);
    for k in 0..100 {
        let mut fo = sample_offer.clone();
        fo["mark"] = json!("m1");
        ada.receive(&format!("fake-{k}"), &fo);
    }
    for k in 0..16 {
        ada.receive(
            "bob",
            &json!({"type":"candidate","mark":"m1","candidate":{"candidate":"candidate:1 1 UDP 1 127.0.0.1 9 typ host"},"junk":junk,"k":k}),
        );
    }
    pump(0.5);
    ada.drain();
    run(&ada, "window.stats()");
    until("stats", &[&ada], |_, ev| {
        if ev["type"] == "stats" {
            assert_eq!(ev["peers"], 0, "a link to somebody not in the call: {ev}");
            assert!(
                ev["waitingBytes"].as_u64().unwrap() < 16_384,
                "candidate junk retained: {ev}"
            );
            return true;
        }
        false
    });
    ada.end();
    eve.end();
    println!("only the roster gets links verified");
}

/// Incoming signals before the page finishes loading cannot drop `mute(true)`, markless offers
/// are ignored, and so are offers from somebody not in the call.
fn verify_early_signal_flood_keeps_mute_and_rejects_markless_offers() {
    let ada = Call::synthetic(440).unwrap();
    let ben = Call::synthetic(880).unwrap();
    assert_non_persistent_and_no_real_capture(&ada);
    assert_non_persistent_and_no_real_capture(&ben);
    for i in 0..260 {
        ada.receive("ben", &json!({"type":"junk","i":i}));
    }
    ada.mute(true);
    let wait_load = Instant::now();
    while !ada.loaded() {
        pump(0.02);
        assert!(
            wait_load.elapsed() < Duration::from_secs(10),
            "ada never loaded"
        );
    }
    ada.roster(&[("ben", true)]);
    ben.roster(&[("ada", false)]);
    ben.offer("ada");
    let mut ada_heard_880 = 0;
    let mut ben_heard_silent = 0;
    let mut sample_offer = Value::Null;
    let start = Instant::now();
    while !(ada_heard_880 >= 3 && ben_heard_silent >= 3 && !sample_offer.is_null()) {
        pump(0.02);
        assert!(
            start.elapsed() < Duration::from_secs(12),
            "early flood mute timeout: ada={ada_heard_880} silent={ben_heard_silent}"
        );
        for ev in ada.drain() {
            if ev["type"] == "signal" {
                ben.receive("ada", &ev["data"]);
            } else if ev["type"] == "tone" && (ev["hz"].as_f64().unwrap() - 880.).abs() < 18. {
                ada_heard_880 += 1;
            }
        }
        for ev in ben.drain() {
            if ev["type"] == "signal" {
                if ev["data"]["type"] == "offer" {
                    sample_offer = ev["data"].clone();
                }
                ada.receive("ben", &ev["data"]);
            } else if ev["type"] == "tone" {
                let hz = ev["hz"].as_f64().unwrap();
                assert!(
                    (hz - 440.).abs() >= 18.,
                    "muted microphone leaked 440Hz after early signal flood"
                );
                if hz < 18. {
                    ben_heard_silent += 1;
                }
            }
        }
    }

    // Markless offer must be rejected.
    let mut markless = sample_offer.clone();
    markless.as_object_mut().unwrap().remove("mark");
    ada.roster(&[("ben", true), ("stranger", false)]);
    ada.receive("stranger", &markless);
    pump(0.3);
    for ev in ada.drain() {
        assert!(
            !(ev["type"] == "signal" && ev["to"] == "stranger" && ev["data"]["type"] == "answer"),
            "markless offer was answered: {ev}"
        );
    }

    // Not in the roster: no answer, however many offers.
    let mut flooded = sample_offer;
    for k in 0..200 {
        flooded["mark"] = json!(format!("f-{k}"));
        ada.receive("spammer", &flooded);
    }
    let mut answers = 0usize;
    let t = Instant::now();
    while t.elapsed() < Duration::from_millis(600) {
        pump(0.02);
        for ev in ada.drain() {
            if ev["type"] == "signal" && ev["to"] == "spammer" && ev["data"]["type"] == "answer" {
                answers += 1;
            }
        }
    }
    assert_eq!(answers, 0);
    ada.end();
    ben.end();
    println!("mute through a flood and refused offers verified");
}
