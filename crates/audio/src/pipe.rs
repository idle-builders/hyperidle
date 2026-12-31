//! The call page as a program, for a call between two Macs (`tools/two-macs/caller.py`): orders come
//! in on stdin and events go out on stdout, one JSON object per line. The microphone is a tone and
//! the speaker a meter; the network settings are the app's.
use super::*;
use objc2::MainThreadMarker;
use objc2_foundation::{NSDate, NSRunLoop};
use serde_json::Value;
use std::io::{BufRead, Write};

pub fn run(hz: &str) {
    let mtm = MainThreadMarker::new().unwrap();
    objc2_app_kit::NSApplication::sharedApplication(mtm).finishLaunching();
    let _window = probe::window(mtm);
    let ours = "media.config={iceServers:[]};";
    let page = test_page(hz);
    assert!(page.contains(ours));
    let call = Call::create(&page.replace(ours, "")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<Value>();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let _ = tx.send(serde_json::from_str(&line.unwrap()).unwrap());
        }
    });
    loop {
        NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.01));
        loop {
            let order = match rx.try_recv() {
                Ok(order) => order,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(_) => return,
            };
            let who = order["who"].as_str().unwrap_or_default();
            match order["op"].as_str().unwrap() {
                "receive" => call.receive(who, &order["data"]),
                "offer" => call.offer(who),
                "remove" => call.remove(who),
                "roster" => {
                    let others = order["others"].as_array().unwrap();
                    let others: Vec<_> = others
                        .iter()
                        .map(|o| (o[0].as_str().unwrap(), o[1].as_bool().unwrap()))
                        .collect();
                    call.roster(&others);
                }
                "mute" => call.mute(order["on"].as_bool().unwrap()),
                other => panic!("unknown order {other}"),
            }
        }
        let mut out = std::io::stdout().lock();
        for event in call.drain() {
            writeln!(out, "{event}").unwrap();
        }
        out.flush().unwrap();
    }
}
