#[cfg(target_os = "macos")]
mod imp {
    use super::super::*;
    use crate::design::controls::{Css, record};
    use std::{
        io::{self, BufRead, BufReader},
        os::unix::fs::PermissionsExt,
        path::{Path, PathBuf},
        process::{Child, Stdio},
        sync::{
            OnceLock,
            atomic::{AtomicU64, Ordering},
        },
    };

    /// speech.ts, when the helper ends without saying why.
    const STOPPED: &str = "The speech helper stopped unexpectedly.";
    static NEXT_CAPTURE_ID: AtomicU64 = AtomicU64::new(1);

    /// Composer.tsx keeps the text on either side of the selection at the start of dictation.
    struct Selection {
        before: String,
        after: String,
        partial: Option<u64>,
    }
    impl Selection {
        fn new(edit: &TextEdit) -> Self {
            let (from, to) = edit.range();
            Self {
                partial: None,
                before: edit.text[..from].to_owned(),
                after: edit.text[to..].to_owned(),
            }
        }
        fn replace(&mut self, edit: &mut TextEdit, said: &str) {
            let mut text = self.before.clone();
            if !said.is_empty() && text.chars().next_back().is_some_and(|c| !js_space(c)) {
                text.push(' ');
            }
            text.push_str(said);
            let caret = text.len();
            if !said.is_empty()
                && self
                    .after
                    .chars()
                    .next()
                    .is_some_and(|c| !js_space(c) && !".,;:!?)]".contains(c))
            {
                text.push(' ');
            }
            text.push_str(&self.after);
            // Amend only our own last partial. A manual edit starts another undo step.
            if self.partial == Some(edit.content_revision()) {
                let depth = edit.history_len().0;
                edit.amend_text(text);
                edit.set_caret(caret);
                self.partial = (edit.history_len().0 == depth).then(|| edit.content_revision());
            } else if edit.text != text {
                edit.undo_group(|edit| {
                    edit.amend_text(text);
                    edit.set_caret(caret);
                });
                self.partial = Some(edit.content_revision());
            } else {
                edit.set_caret(caret);
            }
        }
    }

    #[derive(Debug, PartialEq)]
    enum Heard {
        Partial(String),
        Final(String),
        Failed(String),
    }

    fn parse(line: &str) -> Option<Heard> {
        let data = crate::local::json(line)?;
        let field = |k| crate::reader::string(&data, k);
        match field("kind")? {
            "partial" => Some(Heard::Partial(field("text")?.into())),
            "final" => Some(Heard::Final(field("text")?.into())),
            "error" => {
                let message = field("message")?;
                (!message.trim().is_empty()).then(|| Heard::Failed(message.into()))
            }
            _ => None,
        }
    }

    struct Helper {
        child: Child,
        rx: Receiver<Heard>,
    }
    impl Helper {
        fn spawn(cmd: &mut std::process::Command, wake: rune::Waker) -> io::Result<Self> {
            let mut child = cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()?;
            let output = child.stdout.take().unwrap();
            let (tx, rx) = mpsc::channel();
            let helper = Self { child, rx };
            std::thread::Builder::new()
                .name("speech".into())
                .spawn(move || {
                    for line in BufReader::new(output).lines() {
                        let Some(heard) = line.ok().and_then(|s| parse(&s)) else {
                            break;
                        };
                        let finished = !matches!(heard, Heard::Partial(_));
                        if tx.send(heard).is_err() {
                            return;
                        }
                        wake();
                        if finished {
                            return;
                        }
                    }
                    // A closed channel says the helper ended without its last words.
                    drop(tx);
                    wake();
                })?;
            Ok(helper)
        }
        fn stop(&mut self) {
            self.child.stdin.take();
        }
        fn terminate(&mut self) {
            self.stop();
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
    impl Drop for Helper {
        fn drop(&mut self) {
            self.terminate();
        }
    }

    fn is_executable_file(path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }

    fn resolve_helper(dir: &Path) -> Option<PathBuf> {
        [
            Some(dir.join("speech-helper")),
            dir.parent().map(|p| p.join("Resources/speech-helper")),
        ]
        .into_iter()
        .flatten()
        .find(|p| is_executable_file(p))
    }

    pub(crate) fn path() -> Option<&'static PathBuf> {
        static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
        PATH.get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            resolve_helper(exe.parent()?)
        })
        .as_ref()
    }

    pub(in crate::composer) struct Capture {
        id: u64,
        scope: Scope,
        helper: Helper,
        selection: Selection,
        spoke: bool,
        /// Told to stop, and the last words have not come yet.
        stopped: bool,
    }
    impl Capture {
        fn new(scope: Scope, helper: Helper, selection: Selection) -> Self {
            Self {
                id: NEXT_CAPTURE_ID.fetch_add(1, Ordering::Relaxed),
                scope,
                helper,
                selection,
                spoke: false,
                stopped: false,
            }
        }
        fn stop(&mut self) {
            self.helper.stop();
            self.stopped = true;
        }
    }

    impl State {
        fn helper_path(&self) -> Option<&Path> {
            #[cfg(test)]
            if let Some(p) = &self.composer.test_helper {
                return Some(p.as_path());
            }
            path().map(PathBuf::as_path)
        }

        fn speech_scope(&self) -> Option<&Scope> {
            let session = self.status.as_ref().ok()?;
            if session.user.is_empty() || self.huddle.active() {
                return None;
            }
            let scope = self.composer.scope()?;
            let thread = match self.box_page()? {
                BoxPage::New if self.composer.starts() => "",
                BoxPage::Conversation(t) | BoxPage::Task(t) | BoxPage::Review(t)
                    if !self.composer.starts() =>
                {
                    t
                }
                _ => return None,
            };
            (session.scope(thread) == *scope).then_some(scope)
        }

        fn start_speech(&mut self, scope: &Scope) {
            // Not while a message is on its way or a word is half composed.
            if self.speech_scope() != Some(scope)
                || self.composer.capture.is_some()
                || self.composer.pending.is_some()
                || self.composer.edit.is_composing()
                || self.delivery_for(scope).is_some()
            {
                return;
            }
            let (Some(path), Some(wake)) = (
                self.helper_path().map(Path::to_path_buf),
                self.reader.wake.clone(),
            ) else {
                return;
            };
            self.composer.speech_problem = None;
            match Helper::spawn(&mut std::process::Command::new(path), wake) {
                Ok(helper) => {
                    self.composer.capture = Some(Capture::new(
                        scope.clone(),
                        helper,
                        Selection::new(&self.composer.edit),
                    ));
                }
                Err(error) => {
                    self.composer.speech_problem =
                        Some(format!("The speech helper could not start: {error}"));
                }
            }
        }

        fn stop_speech(&mut self, scope: &Scope, id: u64) {
            if self.speech_scope() != Some(scope) {
                if self
                    .composer
                    .capture
                    .as_ref()
                    .is_some_and(|c| Some(&c.scope) != self.speech_scope())
                {
                    self.composer.capture = None;
                }
                return;
            }
            if let Some(c) = self.composer.capture.as_mut()
                && c.id == id
                && c.scope == *scope
                && !c.stopped
            {
                c.stop();
            }
        }

        /// Whether anything changed, and whether the last words arrived.
        fn process_speech(&mut self) -> (bool, bool) {
            let Some(capture_scope) = self.composer.capture.as_ref().map(|c| &c.scope) else {
                return (false, false);
            };
            if self.speech_scope() != Some(capture_scope) {
                self.composer.capture = None;
                return (true, false);
            }
            let (mut changed, mut said_all) = (false, false);
            while let Some(c) = &mut self.composer.capture {
                let heard = match c.helper.rx.try_recv() {
                    Ok(h) => h,
                    Err(mpsc::TryRecvError::Empty) => break,
                    // speech.ts says nothing when a helper told to stop ends without
                    // its words, so the box goes on waiting for them.
                    Err(_) if c.stopped => {
                        let _ = c.helper.child.try_wait();
                        break;
                    }
                    Err(_) => Heard::Failed(STOPPED.into()),
                };
                let done = !matches!(heard, Heard::Partial(_));
                said_all = matches!(heard, Heard::Final(_));
                match heard {
                    Heard::Failed(reason) => self.composer.speech_problem = Some(reason),
                    Heard::Partial(s) | Heard::Final(s) => {
                        if !s.is_empty() || c.spoke {
                            if !s.is_empty() {
                                c.spoke = true;
                            }
                            c.selection.replace(&mut self.composer.edit, &s);
                            self.composer.last_text.clone_from(&self.composer.edit.text);
                            self.composer.active = 0;
                            self.save_edit();
                        }
                    }
                }
                changed = true;
                if done {
                    self.composer.capture = None;
                    break;
                }
            }
            (changed, said_all)
        }

        pub(crate) fn poll_speech(&mut self, tx: &mut Tx) -> bool {
            let (changed, said_all) = self.process_speech();
            if said_all && self.speech_scope().is_some() {
                tx.focus("message-draft", false);
            }
            changed
        }
    }

    /// Composer.tsx's Record, where this computer can write down speech.
    pub(in crate::composer) fn record_button(state: &State) -> Option<El> {
        // A huddle already writes down what you say.
        if state.huddle.active() && state.helper_path().is_some() {
            let off = record("dictate", "Record", false)
                .help("Your words are already written down in the huddle");
            return Some(off.off(true));
        }
        let scope = state.speech_scope().cloned()?;
        match &state.composer.capture {
            None => {
                state.helper_path()?;
                state.reader.wake.as_ref()?;
                Some(
                    record("dictate", "Record", false)
                        .on_press(move |s: &mut State| s.start_speech(&scope)),
                )
            }
            Some(c) if c.scope != scope => None,
            Some(c) if !c.stopped => {
                let id = c.id;
                Some(
                    record("dictate", "Stop", true)
                        .on_press(move |s: &mut State| s.stop_speech(&scope, id)),
                )
            }
            Some(_) => Some(record("dictate", "Stop", true).off(true)),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use rune::TextEdit;

        /// spoken.test.ts
        #[test]
        fn spoken_words_get_the_spaces_around_them() {
            for (before, said, after, text, caret) in [
                ("", "Ship it", "", "Ship it", 7),
                ("Hi", "ship it", "", "Hi ship it", 10),
                ("Hi ", "ship it", "", "Hi ship it", 10),
                ("", "Ship it", "today", "Ship it today", 7),
                ("", "Ship it", ".", "Ship it.", 7),
                ("Hi", "", " there", "Hi there", 2),
            ] {
                let mut edit = TextEdit::new(&format!("{before}{after}"));
                edit.set_selection(before.len(), before.len());
                Selection::new(&edit).replace(&mut edit, said);
                assert_eq!((edit.text.as_str(), edit.range()), (text, (caret, caret)));
            }
        }

        #[test]
        fn selection_is_replaced_once_with_each_result() {
            let mut edit = TextEdit::new("🍵 before OLD, after");
            let from = edit.text.find("OLD").unwrap();
            edit.set_selection(from + 3, from);
            let mut selection = Selection::new(&edit);
            selection.replace(&mut edit, "first");
            assert_eq!(edit.text, "🍵 before first, after");
            // A format button can edit the box between two results. Composer.tsx uses the
            // text from when Record was pressed for every result.
            edit.insert("**bold**");
            selection.replace(&mut edit, "next 🦀");
            assert_eq!(edit.text, "🍵 before next 🦀, after");
            assert_eq!(
                edit.range(),
                ("🍵 before next 🦀".len(), "🍵 before next 🦀".len())
            );
            let mut edit = TextEdit::new("ab");
            edit.set_selection(1, 1);
            let mut selection = Selection::new(&edit);
            selection.replace(&mut edit, "β");
            assert_eq!(edit.text, "a β b");
            selection.replace(&mut edit, "γ");
            assert_eq!(edit.text, "a γ b");
            selection.replace(&mut edit, "");
            assert_eq!(edit.text, "ab");
            // Multi-byte CJK, combining mark, and ZWJ emoji boundaries never corrupt Unicode.
            let mut unicode = TextEdit::new("日本語e\u{0301}👨‍👩‍👧‍👦世界");
            let start = "日本語e\u{0301}".len();
            let end = start + "👨‍👩‍👧‍👦".len();
            unicode.set_selection(end, start);
            let mut sel = Selection::new(&unicode);
            sel.replace(&mut unicode, "こんにちは");
            assert_eq!(unicode.text, "日本語e\u{0301} こんにちは 世界");
            assert_eq!(
                unicode.range(),
                (
                    "日本語e\u{0301} こんにちは".len(),
                    "日本語e\u{0301} こんにちは".len()
                )
            );
            sel.replace(&mut unicode, "完了!");
            assert_eq!(unicode.text, "日本語e\u{0301} 完了! 世界");
        }

        #[test]
        fn resolve_helper_requires_executable_file_and_prefers_sibling() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let macos = root.path().join("Contents/MacOS");
            let resources = root.path().join("Contents/Resources");
            std::fs::create_dir_all(&macos).unwrap();
            std::fs::create_dir_all(&resources).unwrap();
            assert_eq!(resolve_helper(&macos), None);

            // A directory named speech-helper is ignored.
            let dir_helper = macos.join("speech-helper");
            std::fs::create_dir(&dir_helper).unwrap();
            assert_eq!(resolve_helper(&macos), None);
            std::fs::remove_dir(&dir_helper).unwrap();

            // Non-executable sibling is skipped in favor of executable Resources helper.
            let sibling = macos.join("speech-helper");
            let bundled = resources.join("speech-helper");
            std::fs::write(&sibling, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o644)).unwrap();
            std::fs::write(&bundled, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&bundled, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(resolve_helper(&macos), Some(bundled));

            // Executable sibling takes precedence over Resources.
            std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(resolve_helper(&macos), Some(sibling));
        }
    }

    #[cfg(test)]
    mod process_tests {
        use super::*;
        use std::time::Duration;

        #[test]
        fn stopping_reads_the_final_result_and_reaps_the_process() {
            let mut helper = Helper::spawn(
                std::process::Command::new("/bin/sh").args([
                    "-c",
                    r#"echo '{"kind":"partial","text":"first"}'
cat >/dev/null
echo '{"kind":"final","text":"last"}'"#,
                ]),
                std::sync::Arc::new(|| {}),
            )
            .unwrap();
            let timeout = Duration::from_secs(3);
            assert_eq!(
                helper.rx.recv_timeout(timeout).unwrap(),
                Heard::Partial("first".into())
            );
            helper.stop();
            assert_eq!(
                helper.rx.recv_timeout(timeout).unwrap(),
                Heard::Final("last".into())
            );
            drop(helper);
            // One that ends without saying anything readable only closes its pipe.
            for script in [
                "exit 1",
                "echo invalid",
                r#"echo '{"kind":"error","message":"   "}'"#,
            ] {
                let helper = Helper::spawn(
                    std::process::Command::new("/bin/sh").args(["-c", script]),
                    std::sync::Arc::new(|| {}),
                )
                .unwrap();
                assert_eq!(
                    helper.rx.recv_timeout(timeout),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                );
            }
            {
                let helper = Helper::spawn(
                    std::process::Command::new("/bin/sh")
                        .args(["-c", r#"echo '{"kind":"error","message":"No access"}'"#]),
                    std::sync::Arc::new(|| {}),
                )
                .unwrap();
                let heard = helper.rx.recv_timeout(timeout).unwrap();
                assert!(matches!(heard, Heard::Failed(ref msg) if !msg.trim().is_empty()));
            }
            let mut helper = Helper::spawn(
                std::process::Command::new("/bin/sh").args(["-c", "exec cat"]),
                std::sync::Arc::new(|| {}),
            )
            .unwrap();
            helper.terminate();
            assert!(helper.child.try_wait().unwrap().is_some());
        }
    }

    #[cfg(test)]
    mod ui {
        use super::*;
        use crate::{
            app::Session,
            local::{Connection, Endpoint},
            reader::Reader,
        };
        use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime};
        use std::time::{Duration, Instant};

        fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
            let p = dir.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        }

        fn process_alive(pid: u32) -> bool {
            std::process::Command::new("/bin/kill")
                .args(["-0", &pid.to_string()])
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        }

        fn test_state(root: &Path) -> (State, Scope, mpsc::Receiver<Command>) {
            let session = Session {
                link: Connection {
                    workspace: "home".into(),
                    boot: "b".into(),
                    endpoint: Endpoint::Local(1),
                    key: "key".into(),
                },
                user: "ada".into(),
            };
            let scope = session.scope("thread");
            let (commands, requests) = mpsc::channel();
            let mut s = State {
                status: Ok(session),
                commands: Some(commands),
                reader: {
                    let mut reader = Reader::test_thread();
                    reader.test_show(
                        r#"{"thread":{"id":"thread","computedTitle":"Thread"},"messages":[],"members":[{"id":"bo","isAgent":false}]}"#,
                    );
                    reader
                },
                moment: None,
                ..crate::initial(root.into())
            };
            s.reader.wake = Some(std::sync::Arc::new(|| {}));
            s.open_composer("thread");
            (s, scope, requests)
        }

        #[test]
        fn partial_saves_without_sending_and_switch_ends_capture() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, scope, requests) = test_state(root.path());
            s.composer.edit.insert("Hi");
            let start = |s: &mut State| {
                let helper = Helper::spawn(
                    std::process::Command::new("/bin/sh").args([
                        "-c",
                        r#"echo '{"kind":"partial","text":"friends"}'
cat >/dev/null
echo '{"kind":"final","text":"all"}'"#,
                    ]),
                    std::sync::Arc::new(|| {}),
                )
                .unwrap();
                s.composer.capture = Some(Capture::new(
                    scope.clone(),
                    helper,
                    Selection::new(&s.composer.edit),
                ));
            };
            start(&mut s);
            let limit = Instant::now() + Duration::from_secs(4);
            while s.composer.edit.text != "Hi friends" {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!s.can_send());
            s.submit_message();
            assert!(requests.try_recv().is_err());
            assert_eq!(scope.load(root.path()).unwrap().unwrap().text, "Hi friends");
            s.composer.capture.as_mut().unwrap().stop();
            while s.composer.capture.is_some() {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(s.composer.edit.text, "Hi all");
            s.composer.edit.undo();
            assert_eq!(s.composer.edit.text, "Hi");
            s.composer.edit.undo();
            assert_eq!(s.composer.edit.text, "");
            s.composer.edit.redo();
            s.composer.edit.redo();
            assert_eq!(s.composer.edit.text, "Hi all");
            assert!(s.can_send());
            assert!(requests.try_recv().is_err());
            start(&mut s);
            s.status.as_mut().unwrap().user = "ben".into();
            s.process_speech();
            assert!(s.composer.capture.is_none());
            assert_eq!(scope.load(root.path()).unwrap().unwrap().text, "Hi all");
        }

        #[test]
        fn blank_error_message_falls_back_to_generic_failure() {
            assert_eq!(parse(r#"{"kind":"error","message":""}"#), None);
            assert_eq!(parse(r#"{"kind":"error","message":"   "}"#), None);
        }

        #[test]
        fn empty_final_without_speech_preserves_existing_selection() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, scope, _) = test_state(root.path());
            s.composer.edit = TextEdit::new("Keep THIS text");
            s.composer.edit.set_selection(5, 9);
            let helper = Helper::spawn(
                std::process::Command::new("/bin/sh").args([
                    "-c",
                    r#"cat >/dev/null
echo '{"kind":"final","text":""}'"#,
                ]),
                std::sync::Arc::new(|| {}),
            )
            .unwrap();
            s.composer.capture = Some(Capture::new(
                scope.clone(),
                helper,
                Selection::new(&s.composer.edit),
            ));
            s.composer.capture.as_mut().unwrap().stop();
            let limit = Instant::now() + Duration::from_secs(3);
            while s.composer.capture.is_some() {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(s.composer.edit.text, "Keep THIS text");
            assert!(scope.load(root.path()).unwrap().is_none());
        }

        #[test]
        fn stale_capture_scope_never_writes_into_another_thread() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, scope, _) = test_state(root.path());
            let helper = Helper::spawn(
                std::process::Command::new("/bin/sh").args([
                    "-c",
                    r#"echo '{"kind":"partial","text":"leaked"}'
exec cat"#,
                ]),
                std::sync::Arc::new(|| {}),
            )
            .unwrap();
            let pid = helper.child.id();
            s.composer.capture = Some(Capture::new(
                scope,
                helper,
                Selection::new(&s.composer.edit),
            ));
            // Simulate account & composer scope changing to another user while capture is still held.
            s.status.as_mut().unwrap().user = "ben".into();
            let other_scope = s.status.as_ref().unwrap().scope("thread");
            s.composer.set_test_scope(other_scope.clone());
            let (changed, ..) = s.process_speech();
            assert!(changed);
            assert!(s.composer.capture.is_none());
            assert_eq!(s.composer.edit.text, "");
            assert!(other_scope.load(root.path()).unwrap().is_none());
            assert!(!process_alive(pid));
        }

        #[test]
        fn submit_clears_stale_speech_problem_and_renders_problem_below_buttons() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, _, _requests) = test_state(root.path());
            s.composer.edit = TextEdit::new("Hello");
            s.composer.speech_problem = Some(
                "Recording needs Dictation on. Turn it on in System Settings → Keyboard → Dictation."
                    .into(),
            );
            let mut rt = Runtime::new(
                s,
                |st, _| col().w_full().h_full().child(crate::composer::view(st)),
                (720., 580.),
                Env::new(false, 2.),
            );
            rt.frame(1. / 60.);
            let send = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("send-message"))
                .unwrap();
            let problem = rt
                .elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("speech-problem"));
            assert!(
                problem.is_some(),
                "speech problem should be rendered with key speech-problem"
            );
            let problem_rect = problem.unwrap().rect;
            assert!(
                problem_rect[1] >= send.rect[1] + send.rect[3] - 1.0,
                "speech problem should render below the action button row, not inline before Send: problem={problem_rect:?} send={:?}",
                send.rect
            );
            // Composer.tsx clears it only when Record is pressed again.
            rt.update(|st, _| st.submit_message());
            assert!(rt.state.composer.speech_problem.is_some());
        }

        #[test]
        fn active_capture_always_renders_stop_button_in_controls() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, scope, _requests) = test_state(root.path());
            let helper = Helper::spawn(
                std::process::Command::new("/bin/sh").args(["-c", "exec cat"]),
                std::sync::Arc::new(|| {}),
            )
            .unwrap();
            s.composer.capture = Some(Capture::new(
                scope,
                helper,
                Selection::new(&s.composer.edit),
            ));
            let mut rt = Runtime::new(
                s,
                |st, _| col().w_full().h_full().child(crate::composer::view(st)),
                (720., 580.),
                Env::new(false, 2.),
            );
            rt.frame(1. / 60.);
            assert!(
                rt.find("dictate").is_some(),
                "active capture must render Stop button even when sibling speech-helper is absent"
            );
        }

        #[test]
        fn stale_stop_never_starts_new_capture_and_double_start_never_stops() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let script = write_script(
                root.path(),
                "helper.sh",
                r#"echo '{"kind":"partial","text":"live"}'
cat >/dev/null
echo '{"kind":"final","text":"done"}'"#,
            );
            let (mut s, scope, _) = test_state(root.path());
            s.composer.test_helper = Some(script);

            // Start once; a duplicate start_speech must not stop or replace the capture.
            s.start_speech(&scope);
            let first_id = s.composer.capture.as_ref().unwrap().id;
            let first_pid = s.composer.capture.as_ref().unwrap().helper.child.id();
            s.start_speech(&scope);
            assert_eq!(s.composer.capture.as_ref().unwrap().id, first_id);
            assert!(!s.composer.capture.as_ref().unwrap().stopped);

            // Wait for partial, stop explicitly, wait for final.
            let limit = Instant::now() + Duration::from_secs(3);
            while s.composer.edit.text != "live" {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            s.stop_speech(&scope, first_id);
            while s.composer.capture.is_some() {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(s.composer.edit.text, "done");
            assert!(!process_alive(first_pid));

            // A stale Stop press after capture already ended must NOT start a new recording.
            s.stop_speech(&scope, first_id);
            assert!(s.composer.capture.is_none());

            // Starting a second capture and firing a stale Stop for first_id must NOT stop the second capture.
            s.start_speech(&scope);
            let second_id = s.composer.capture.as_ref().unwrap().id;
            assert_ne!(second_id, first_id);
            s.stop_speech(&scope, first_id);
            assert!(!s.composer.capture.as_ref().unwrap().stopped);
            s.composer.capture = None;
        }

        /// Composer.tsx stays on "stopping" until the words come, and speech.ts says nothing
        /// when a helper told to stop ends without them: nothing gives up.
        #[test]
        fn a_helper_that_ends_after_stop_without_words_is_waited_for() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, scope, _) = test_state(root.path());
            s.composer.test_helper = Some(write_script(
                root.path(),
                "silent.sh",
                r#"echo '{"kind":"partial","text":"so far"}'
cat >/dev/null"#,
            ));
            s.start_speech(&scope);
            let id = s.composer.capture.as_ref().unwrap().id;
            let pid = s.composer.capture.as_ref().unwrap().helper.child.id();
            let limit = Instant::now() + Duration::from_secs(20);
            while s.composer.edit.text != "so far" {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            s.stop_speech(&scope, id);
            // A second Stop press while waiting does nothing.
            s.stop_speech(&scope, id);
            // Its pipe closing is the last thing there is to hear.
            let heard = &s.composer.capture.as_ref().unwrap().helper.rx;
            assert_eq!(
                heard.recv_timeout(Duration::from_secs(20)),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            // It is gone, and reaped, a moment after its pipe closes.
            while process_alive(pid) {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(s.composer.capture.is_some() && !s.can_send());
            assert_eq!(s.composer.speech_problem, None);
            assert_eq!(s.composer.edit.text, "so far");

            // Leaving the conversation while waiting clears the stopping state so Record returns.
            s.open_composer("other-thread");
            assert!(s.composer.capture.is_none());
            s.open_composer("thread");
            assert!(s.composer.capture.is_none() && s.can_send());
        }

        #[test]
        fn helper_error_after_stop_clears_waiting_and_shows_its_words() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, scope, _) = test_state(root.path());
            s.composer.test_helper = Some(write_script(
                root.path(),
                "err-after-stop.sh",
                r#"echo '{"kind":"partial","text":"half"}'
cat >/dev/null
echo '{"kind":"error","message":"No speech heard."}'"#,
            ));
            s.start_speech(&scope);
            let id = s.composer.capture.as_ref().unwrap().id;
            let limit = Instant::now() + Duration::from_secs(10);
            while s.composer.edit.text != "half" {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            s.stop_speech(&scope, id);
            while s.composer.capture.is_some() {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                s.composer.speech_problem.as_deref(),
                Some("No speech heard.")
            );
            assert_eq!(s.composer.edit.text, "half");
            assert!(s.can_send());
        }

        #[test]
        fn full_ui_flow_blocks_edits_ime_send_and_huddle_overlap() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let script = write_script(
                root.path(),
                "flow.sh",
                r#"echo '{"kind":"partial","text":"世界"}'
cat >/dev/null
echo '{"kind":"final","text":"世界 🦀"}'"#,
            );
            let (mut s, scope, requests) = test_state(root.path());
            s.composer.test_helper = Some(script);
            s.composer.edit = TextEdit::new("Hi OLD!");
            s.composer.edit.set_selection(6, 3); // reversed selection over "OLD"

            let mut rt = Runtime::new(
                s,
                |st, _| crate::reader::view(st, col().w_full().h_full()),
                (720., 580.),
                Env::new(false, 2.),
            );
            rt.frame(1. / 60.);

            // While a word is half composed Record stays, and starts nothing.
            rt.update(|_, tx| tx.focus("message-draft", false));
            rt.frame(1. / 60.);
            rt.ime(Ime::Preedit("に".into(), Some((0, 3)), Vec::new()));
            rt.frame(1. / 60.);
            assert!(rt.state.composer.edit.is_composing());
            assert!(rt.find("dictate").is_some());
            rt.update(|st, _| st.start_speech(&scope));
            assert!(rt.state.composer.capture.is_none());

            // Ending the preedit leaves Record beside Start huddle.
            rt.ime(Ime::Preedit(String::new(), None, Vec::new()));
            rt.frame(1. / 60.);
            assert!(!rt.state.composer.edit.is_composing());
            assert!(rt.find("dictate").is_some());
            assert!(rt.find("start-huddle").is_some());

            // Click Record button explicitly.
            let (rx, ry) = rt.find("dictate").unwrap();
            rt.pointer_down(rx, ry);
            rt.pointer_up(rx, ry);
            rt.frame(1. / 60.);
            assert!(rt.state.composer.recording());
            // The header's Huddle stays while recording, as in the old app.
            assert!(rt.find("start-huddle").is_some());
            assert!(rt.find("format-bold").is_some());

            let limit = Instant::now() + Duration::from_secs(3);
            while rt.state.composer.edit.text != "Hi 世界!" {
                assert!(Instant::now() < limit);
                rt.update(|st, tx| {
                    st.poll_speech(tx);
                });
                std::thread::sleep(Duration::from_millis(5));
            }
            rt.frame(1. / 60.);

            let (x, y) = rt.find("format-bold").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1. / 60.);
            let formatted = rt.state.composer.edit.text.clone();
            assert_ne!(formatted, "Hi 世界!");

            // Typing, paste, IME, and Cmd+Enter cannot mutate or send while recording.
            rt.key(KeyEvent {
                key: Key::Text("X".into()),
                mods: Mods::default(),
            });
            rt.paste("NOPE");
            rt.ime(Ime::Commit("だめ".into()));
            rt.key(KeyEvent {
                key: Key::Enter,
                mods: Mods {
                    cmd: true,
                    ..Default::default()
                },
            });
            rt.frame(1. / 60.);
            assert_eq!(rt.state.composer.edit.text, formatted);
            assert!(requests.try_recv().is_err());

            // Click Stop button explicitly.
            let (sx, sy) = rt.find("dictate").unwrap();
            rt.pointer_down(sx, sy);
            rt.pointer_up(sx, sy);
            rt.frame(1. / 60.);
            while rt.state.composer.capture.is_some() {
                assert!(Instant::now() < limit);
                rt.update(|st, tx| {
                    st.poll_speech(tx);
                });
                std::thread::sleep(Duration::from_millis(5));
            }
            rt.frame(1. / 60.);
            assert_eq!(rt.state.composer.edit.text, "Hi 世界 🦀!");
            assert_eq!(
                scope.load(root.path()).unwrap().unwrap().text,
                "Hi 世界 🦀!"
            );
            assert!(requests.try_recv().is_err());
            assert!(rt.state.can_send());
            assert!(rt.state.composer.edit.focused);
            assert!(rt.find("start-huddle").is_some());
        }

        #[test]
        fn spawn_error_helper_error_overlay_and_suspend_leave_no_lingering_process() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let (mut s, scope, _) = test_state(root.path());
            s.composer.edit = TextEdit::new("Keep me");
            s.composer.edit.set_caret(7);

            // 1. Missing binary reports start failure without losing draft.
            s.composer.test_helper = Some(root.path().join("does-not-exist"));
            s.start_speech(&scope);
            assert!(s.composer.capture.is_none());
            assert_eq!(
                s.composer.speech_problem.as_deref(),
                Some("The speech helper could not start: No such file or directory (os error 2)")
            );
            assert_eq!(s.composer.edit.text, "Keep me");

            // 2. Helper error surfaces exact Swift message and reaps process.
            let err_script = write_script(
                root.path(),
                "err.sh",
                r#"echo '{"kind":"error","message":"The microphone is off for HyperIdle."}'
exit 1"#,
            );
            s.composer.test_helper = Some(err_script);
            s.start_speech(&scope);
            let pid = s.composer.capture.as_ref().unwrap().helper.child.id();
            let limit = Instant::now() + Duration::from_secs(3);
            while s.composer.capture.is_some() {
                assert!(Instant::now() < limit);
                s.process_speech();
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                s.composer.speech_problem.as_deref(),
                Some("The microphone is off for HyperIdle.")
            );
            assert_eq!(s.composer.edit.text, "Keep me");
            assert!(!process_alive(pid));

            // 3. Opening an overlay (Find) and suspend_composer both reap active helper immediately.
            let long_script = write_script(root.path(), "long.sh", "exec sleep 30");
            s.composer.test_helper = Some(long_script);
            s.start_speech(&scope);
            let pid_overlay = s.composer.capture.as_ref().unwrap().helper.child.id();
            s.find.active = true;
            let (changed, ..) = s.process_speech();
            assert!(changed);
            assert!(s.composer.capture.is_none());
            assert!(!process_alive(pid_overlay));

            s.find.active = false;
            s.start_speech(&scope);
            let pid_suspend = s.composer.capture.as_ref().unwrap().helper.child.id();
            s.suspend_composer();
            assert!(s.composer.capture.is_none());
            assert!(s.composer.speech_problem.is_none());
            assert!(!process_alive(pid_suspend));
        }

        #[test]
        fn refused_refresh_stops_dictation_and_reaps_helper() {
            let root = hyperidle_domain::temp::TempDir::new().unwrap();
            let helper = write_script(root.path(), "hold.sh", "exec sleep 30");
            let mut live = crate::navigation::refresh_tests::Live::new();
            live.rt.state.profile = root.path().to_path_buf();
            live.rt.state.reader.wake = Some(std::sync::Arc::new(|| {}));
            live.answer(
                "open_thread",
                r#"{"thread":{"id":"t","computedTitle":"Rollout","pinned":false,"resolvedAt":null},"headMessageId":null,"members":[{"id":"u","isAgent":false}],"messages":[]}"#,
            );
            live.rt.update(|s, tx| {
                s.go(crate::route::Route::conversation("t"), tx);
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while live.rt.find("pin-thread").is_none() {
                live.poll();
                assert!(Instant::now() < deadline, "did not load thread");
                std::thread::sleep(Duration::from_millis(5));
            }
            live.rt.update(|s, _| {
                s.composer.test_helper = Some(helper);
                let scope = s.composer.scope().cloned().unwrap();
                s.start_speech(&scope);
            });
            assert!(live.rt.state.composer.recording());
            let pid = live
                .rt
                .state
                .composer
                .capture
                .as_ref()
                .unwrap()
                .helper
                .child
                .id();
            live.refuse("open_thread", "Thread t not found");
            live.rt.update(|s, _| s.changed("thread:t"));
            let deadline = Instant::now() + Duration::from_secs(5);
            while !live.shows("This thread did not load.") {
                live.poll();
                assert!(Instant::now() < deadline, "did not fail");
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!live.rt.state.composer.recording());
            assert!(!process_alive(pid));
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::super::*;

    pub(in crate::composer) struct Capture;

    impl State {
        pub(crate) fn poll_speech(&mut self, _: &mut Tx) -> bool {
            false
        }
    }

    pub(in crate::composer) fn record_button(_: &State) -> Option<El> {
        None
    }
}

#[cfg(target_os = "macos")]
pub(crate) use imp::path as speech_path;
pub(super) use imp::{Capture, record_button};
