use base64::{Engine, engine::general_purpose::STANDARD};
use std::{
    io::{self, BufRead, BufReader, Write},
    process::{Child, Command, Stdio},
    sync::mpsc,
};

pub(super) struct Speech {
    child: Child,
    blocks: mpsc::SyncSender<Vec<u8>>,
    pub(super) lines: mpsc::Receiver<Option<String>>,
}
impl Drop for Speech {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Speech {
    pub(super) fn start(cmd: &mut Command, wake: rune::Waker) -> io::Result<Self> {
        let mut child = cmd
            .arg("--utterances")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let (blocks, rx) = mpsc::sync_channel(20);
        let (tx, lines) = mpsc::sync_channel(16);
        let result = Self {
            child,
            blocks,
            lines,
        };
        std::thread::Builder::new()
            .name("speech-audio".into())
            .spawn(move || {
                for block in rx {
                    if input.write_all(&block).is_err() {
                        break;
                    }
                }
            })?;
        std::thread::Builder::new()
            .name("utterances".into())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    let Ok(event) = serde_json::from_str::<serde_json::Value>(&line) else {
                        break;
                    };
                    match event["kind"].as_str() {
                        Some("partial") => continue,
                        Some("final") => {
                            let Some(text) = event["text"].as_str() else {
                                break;
                            };
                            if text.trim().is_empty() {
                                continue;
                            }
                            if tx.send(Some(text.to_owned())).is_err() {
                                return;
                            }
                            wake();
                        }
                        _ => break,
                    }
                }
                let _ = tx.send(None);
                wake();
            })?;
        Ok(result)
    }
    pub(super) fn feed(&self, pcm: &str) -> bool {
        let Ok(block) = STANDARD.decode(pcm) else {
            return false;
        };
        if block.len() != 6400 {
            return false;
        }
        !matches!(
            self.blocks.try_send(block),
            Err(mpsc::TrySendError::Disconnected(_))
        )
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use base64::{Engine, engine::general_purpose::STANDARD};
    #[test]
    fn only_complete_utterances_and_exact_pcm_blocks() {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            r#"test "$(dd bs=1 count=6400 2>/dev/null | wc -c)" -eq 6400 || exit 1
echo '{"kind":"partial","text":"unfinished"}'
echo '{"kind":"final","text":"First."}'
echo '{"kind":"final","text":"  "}'
echo '{"kind":"final","text":"Second."}'
echo '{"kind":"error","message":"Unavailable"}'"#,
        ]);
        let speech = Speech::start(&mut cmd, std::sync::Arc::new(|| {})).unwrap();
        assert!(!speech.feed("invalid"));
        assert!(!speech.feed(&STANDARD.encode([0; 4])));
        assert!(speech.feed(&STANDARD.encode([0; 6400])));
        for expected in [Some("First."), Some("Second."), None] {
            let line = speech
                .lines
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap();
            assert_eq!(line.as_deref(), expected);
        }
    }

    #[test]
    fn transient_backpressure_drops_blocks_without_failing_but_closed_pipe_fails() {
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args([
            "-c",
            r#"sleep 0.25
dd bs=6400 count=1 >/dev/null 2>&1 || exit 1
echo '{"kind":"final","text":"After delay."}'
exit 0"#,
        ]);
        let speech = Speech::start(&mut cmd, std::sync::Arc::new(|| {})).unwrap();
        let block = STANDARD.encode([0u8; 6400]);
        // Feed more than the 20-block queue capacity while the helper has not started reading yet.
        for _ in 0..40 {
            assert!(
                speech.feed(&block),
                "backpressure while helper starts up must drop excess blocks, not fail speech"
            );
        }
        assert_eq!(
            speech
                .lines
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap()
                .as_deref(),
            Some("After delay.")
        );
        assert_eq!(
            speech
                .lines
                .recv_timeout(std::time::Duration::from_secs(3))
                .unwrap(),
            None
        );
        // Once the helper has exited and closed stdin, writer thread exits and feed() must return false.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while speech.feed(&block) {
            assert!(
                std::time::Instant::now() < deadline,
                "feed must eventually return false after helper exits"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}
