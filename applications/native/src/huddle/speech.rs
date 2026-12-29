//! The speech helper a call writes into: the call's sound goes in, each sentence comes out.

use hyperidle_domain::base64;
use std::{
    io::{self, BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

const STOPPED: &str = "The speech helper stopped unexpectedly.";

#[derive(Debug, PartialEq)]
pub(super) enum Heard {
    Said(String),
    /// The last thing heard from it.
    Failed(String),
}

pub(super) struct Speech {
    child: Child,
    blocks: mpsc::SyncSender<Vec<u8>>,
    pub(super) heard: mpsc::Receiver<Heard>,
}

impl Drop for Speech {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Speech {
    pub(super) fn start(command: &mut Command, wake: rune::Waker) -> io::Result<Self> {
        let mut child = command
            .arg("--utterances")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (blocks, sound) = mpsc::sync_channel(20);
        let (said, heard) = mpsc::channel();
        let speech = Self {
            child,
            blocks,
            heard,
        };
        std::thread::Builder::new()
            .name("speech-audio".into())
            .spawn(move || {
                for block in sound {
                    if input.write_all(&block).is_err() {
                        break;
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("utterances".into())
            .spawn(move || {
                let mut failed = STOPPED.to_owned();
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else {
                        break;
                    };
                    match (event["kind"].as_str(), event["text"].as_str()) {
                        (Some("partial"), _) => {}
                        (Some("final"), Some(text)) if text.trim().is_empty() => {}
                        (Some("final"), Some(text)) => {
                            if said.send(Heard::Said(text.into())).is_err() {
                                return;
                            }
                            wake();
                        }
                        (Some("error"), _) => {
                            if let Some(message) = event["message"].as_str() {
                                failed = message.into();
                            }
                            break;
                        }
                        _ => break,
                    }
                }
                let _ = said.send(Heard::Failed(failed));
                wake();
            })?;
        Ok(speech)
    }

    /// Takes 100 ms of sound, as the page sends it. Sound a slow helper has no room for is lost.
    pub(super) fn feed(&self, pcm: &str) {
        if let Some(block) = base64::decode(pcm)
            && block.len() == 6400
        {
            let _ = self.blocks.try_send(block);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper(script: &str) -> Speech {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        Speech::start(&mut command, std::sync::Arc::new(|| {})).unwrap()
    }

    fn next(speech: &Speech) -> Heard {
        let started = std::time::Instant::now();
        loop {
            if let Ok(heard) = speech.heard.try_recv() {
                return heard;
            }
            assert!(started.elapsed().as_secs() < 20, "nothing heard");
            std::thread::yield_now();
        }
    }

    #[test]
    fn only_whole_blocks_go_in_and_only_finished_sentences_come_out() {
        // The first 6400 bytes it reads are the marked block: nothing shorter went in before it.
        let speech = helper(
            r#"test "$(dd bs=6400 count=1 2>/dev/null | tr -d '\001' | wc -c)" -eq 0 || exit 1
echo '{"kind":"partial","text":"unfinished"}'
echo '{"kind":"final","text":"First."}'
echo '{"kind":"final","text":"  "}'
echo '{"kind":"final","text":"Second."}'
echo '{"kind":"error","message":"Unavailable"}'"#,
        );
        speech.feed("invalid");
        speech.feed("AAAAAA==");
        speech.feed(&format!("{}AQ==", "AQEB".repeat(2133)));
        assert_eq!(next(&speech), Heard::Said("First.".into()));
        assert_eq!(next(&speech), Heard::Said("Second.".into()));
        assert_eq!(next(&speech), Heard::Failed("Unavailable".into()));
    }

    #[test]
    fn a_helper_slow_to_read_loses_sound_and_keeps_going() {
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let go = dir.path().join("go");
        let speech = helper(&format!(
            r#"while [ ! -e '{}' ]; do sleep 0.01; done
dd bs=6400 count=1 >/dev/null 2>&1
echo '{{"kind":"final","text":"After delay."}}'"#,
            go.display()
        ));
        // More than the queue holds, while nothing is reading.
        for _ in 0..40 {
            speech.feed(&format!("{}AA==", "AAAA".repeat(2133)));
        }
        std::fs::write(go, "").unwrap();
        assert_eq!(next(&speech), Heard::Said("After delay.".into()));
        assert_eq!(next(&speech), Heard::Failed(STOPPED.into()));
    }
}
