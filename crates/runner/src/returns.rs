//! Whether a run has handed its work in, waits for an answer, or has to be reminded.
use hyperidle_domain::js_space;
use serde_json::{Value, json};
use std::{
    io,
    path::Path,
    sync::{Arc, Mutex},
};

/// Reminders one stretch of work gets before the run ends `not_returned`.
const MAX_FORCE_RETURNS: u32 = 2;
pub(crate) const TOOL_PREFIX: &str = "mcp__hyperidle__";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wait {
    /// A review or a questionnaire: only its answer ends the wait.
    Ask,
    /// An @mention: any message ends it.
    Mention,
}

#[derive(Default)]
struct State {
    returned: bool,
    waiting: Option<Wait>,
    forced: u32,
}

/// One run's gate, shared by its tools, its Stop hook and its program.
#[derive(Default, Clone)]
pub(crate) struct Gate {
    state: Arc<Mutex<State>>,
    task: Option<Arc<str>>,
    agent: Arc<str>,
    /// The run has a conversation its result belongs in.
    thread: bool,
}

/// A send that asks a person for a review or an answer.
pub(crate) fn asks(name: &str, args: &Value) -> bool {
    name == "send_message"
        && (args.get("review").is_some_and(|v| !v.is_null())
            || args.get("questionnaire").is_some_and(|v| !v.is_null()))
}

fn mentions(text: &str) -> bool {
    text.split(js_space).any(|w| {
        w.strip_prefix('@')
            .and_then(|s| s.chars().next())
            .is_some_and(char::is_alphanumeric)
    })
}

impl Gate {
    pub(crate) fn new(task: Option<&str>, thread: bool, agent: &str) -> Self {
        Self {
            state: Default::default(),
            task: task.filter(|id| !id.is_empty()).map(Into::into),
            agent: agent.into(),
            thread,
        }
    }

    fn returns(&self, name: &str, args: &Value) -> bool {
        match &self.task {
            // A run with a task owns it until it hands it over or closes it.
            Some(id) => {
                name == "edit_task"
                    && args["id"] == **id
                    && (args["state"] == "done"
                        || args["startRun"] == true
                        || args.get("ownerAgentId").is_some_and(|o| {
                            o.is_null()
                                || o.as_str()
                                    .is_some_and(|s| !s.is_empty() && s != &*self.agent)
                        }))
            }
            None => name == "send_message",
        }
    }

    /// A tool call the server accepted.
    pub(crate) fn observe(&self, name: &str, args: &Value) {
        let mut state = self.state.lock().unwrap();
        let send = name == "send_message";
        if asks(name, args) {
            state.waiting = Some(Wait::Ask);
        } else if self.returns(name, args) {
            state.returned = true;
            state.waiting = None;
        } else if send
            && !state.returned
            && state.waiting.is_none()
            && args["text"].as_str().is_some_and(mentions)
        {
            state.waiting = Some(Wait::Mention);
        }
    }

    pub(crate) fn returned(&self) -> bool {
        self.state.lock().unwrap().returned
    }

    pub(crate) fn waiting(&self) -> bool {
        self.state.lock().unwrap().waiting.is_some()
    }

    fn reminder(&self, prefix: &str) -> String {
        const START: &str = "You have not yet returned your work to HyperIdle. Before this turn can end you must call";
        match &self.task {
            Some(id) => format!(
                "{START} {prefix}edit_task (with id \"{id}\" — your task — and either state \"done\" when it is finished, or ownerAgentId set to whoever carries it on). Call it now. If you need a person's review or answer first, call `{prefix}send_message` with a `review` (or a `questionnaire` for a question) and wait for the reply; a plain message does not wait for an answer."
            ),
            None if self.thread => {
                format!("{START} {prefix}send_message (send your result to a thread). Call it now.")
            }
            None => format!(
                "{START} exactly one of: edit_task (hand the task to another agent by setting its owner), or send_message (send your result to a thread). Choose the one that fits and call it now."
            ),
        }
    }

    fn push_locked(&self, state: &mut State, prefix: &str) -> Option<String> {
        if state.returned || state.waiting.is_some() || state.forced >= MAX_FORCE_RETURNS {
            return None;
        }
        state.forced += 1;
        Some(self.reminder(prefix))
    }

    /// The reminder a run that is about to stop gets, if it gets one. Each one counts.
    pub(crate) fn push(&self, prefix: &str) -> Option<String> {
        self.push_locked(&mut self.state.lock().unwrap(), prefix)
    }

    /// What the `return_status` tool answers.
    pub(crate) fn status(&self) -> Value {
        let mut state = self.state.lock().unwrap();
        let forced = state.forced;
        let message = self.push_locked(&mut state, "");
        json!({
            "returned": state.returned,
            "exempt": false,
            "forceCount": forced,
            "budgetLeft": MAX_FORCE_RETURNS.saturating_sub(forced),
            "forceMessage": message,
        })
    }

    /// Something is about to reach the run. If it ends the wait, the next stretch of work has to
    /// return again; what was waited for is handed back in case nothing arrives after all.
    pub(crate) fn resumed(&self, answer: bool) -> Option<Wait> {
        let mut state = self.state.lock().unwrap();
        let waiting = state.waiting?;
        if waiting == Wait::Ask && !answer {
            return None;
        }
        state.waiting = None;
        state.forced = 0;
        Some(waiting)
    }

    pub(crate) fn restore(&self, waiting: Option<Wait>) {
        let mut state = self.state.lock().unwrap();
        if !state.returned && state.waiting.is_none() {
            state.waiting = waiting;
        }
    }
}

/// Below the address of the tools.
pub(crate) const ROUTE: &str = "/return-status";

/// Claude Code asks this hook before it stops; the hook asks the runner. `printf` is part of the
/// shell, so the key is on no command line.
pub(crate) fn install_hook(space: &Path, url: &str, bearer: &str) -> io::Result<()> {
    let dir = space.join(".claude");
    crate::create_private_dir(&dir)?;
    let script = [
        "#!/bin/sh",
        "set +xv",
        "# HyperIdle return-enforcement hook (Claude Code) — auto-generated, do not edit.",
        &format!("response=$(printf 'Authorization: {bearer}' |"),
        &format!("  curl -q --noproxy '*' -fs -X POST '{url}{ROUTE}' -H @- \\"),
        "  -H 'Content-Type: application/json' -d '{}' 2>/dev/null) || exit 0",
        "if [ -n \"$response\" ]; then",
        "  printf \"%s\\n\" \"$response\" >&2",
        "  exit 2",
        "fi",
    ]
    .join("\n");
    write_private(&dir.join("return-check.sh"), script.as_bytes(), 0o700)?;
    let settings = serde_json::to_string_pretty(&json!({
        "hooks": {
            "Stop": [{
                "hooks": [{
                    "type": "command",
                    "command": ".claude/return-check.sh",
                    "bridgeUrl": url,
                }]
            }]
        }
    }))?;
    write_private(&dir.join("settings.json"), settings.as_bytes(), 0o600)
}

/// Writes a new file with exactly these rights. What lay there is replaced, a link never followed.
pub(crate) fn write_private(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    use std::{
        fs::Permissions,
        io::Write,
        os::unix::fs::{OpenOptionsExt, PermissionsExt},
    };
    if let Err(err) = std::fs::remove_file(path)
        && err.kind() != io::ErrorKind::NotFound
    {
        return Err(err);
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    file.write_all(bytes)?;
    file.set_permissions(Permissions::from_mode(mode))
}

#[derive(Debug)]
pub(crate) struct NotReturned {
    pub usage: Option<crate::Usage>,
}
impl std::fmt::Display for NotReturned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Program ended without returning work to HyperIdle")
    }
}
impl std::error::Error for NotReturned {}

/// The program failed, but only after it had handed the work in.
#[derive(Debug)]
pub(crate) struct Returned {
    pub usage: Option<crate::Usage>,
}
impl std::fmt::Display for Returned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Program failed after returning work to HyperIdle")
    }
}
impl std::error::Error for Returned {}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn task() -> Gate {
        Gate::new(Some("t"), true, "a")
    }
    fn conversation() -> Gate {
        Gate::new(None, true, "a")
    }
    fn detached() -> Gate {
        Gate::new(Some(""), false, "a")
    }
    /// Whether it returned, and whether it waits, after one accepted call.
    fn after(gate: Gate, name: &str, args: Value) -> (bool, bool) {
        gate.observe(name, &args);
        (gate.returned(), gate.waiting())
    }

    #[test]
    fn a_task_run_returns_only_by_moving_its_own_task_on() {
        for (name, args, returned) in [
            ("edit_task", json!({"id":"other","ownerAgentId":"b"}), false),
            ("edit_task", json!({"id":"other","state":"done"}), false),
            (
                "edit_task",
                json!({"state":"done","ownerAgentId":"b"}),
                false,
            ),
            (
                "edit_task",
                json!({"title":"Sub","ownerAgentId":"b"}),
                false,
            ),
            ("edit_task", json!({"id":"t","ownerAgentId":"a"}), false),
            ("edit_task", json!({"id":"t","ownerAgentId":""}), false),
            ("edit_task", json!({"id":"t","ownerAgentId":123}), false),
            ("edit_task", json!({"id":"t","startRun":false}), false),
            ("edit_task", json!({"id":"t","state":"review"}), false),
            ("edit_task", json!({"id":"t","state":"accepted"}), false),
            ("edit_task", json!({"id":"t","title":"New"}), false),
            ("edit_task", json!(null), false),
            ("open_task", json!({"id":"t","state":"done"}), false),
            // Only a message asks or calls someone.
            ("edit_task", json!({"id":"t","review":{}}), false),
            ("edit_task", json!({"id":"t","text":"@Pat"}), false),
            ("return_status", json!({}), false),
            ("send_message", json!({"text":"posted"}), false),
            ("edit_task", json!({"id":"t","state":"done"}), true),
            ("edit_task", json!({"id":"t","ownerAgentId":null}), true),
            ("edit_task", json!({"id":"t","startRun":true}), true),
            ("edit_task", json!({"id":"t","ownerAgentId":"b"}), true),
        ] {
            assert_eq!(
                after(task(), name, args.clone()),
                (returned, false),
                "{name} {args}"
            );
        }
    }

    #[test]
    fn a_conversation_returns_by_posting_and_never_by_a_task() {
        for gate in [conversation, detached] {
            assert_eq!(
                after(gate(), "send_message", json!({"text":"hi @Pat"})),
                (true, false)
            );
            assert_eq!(
                after(gate(), "send_message", json!({"verdict":{"choice":"yes"}})),
                (true, false)
            );
            assert_eq!(
                after(gate(), "edit_task", json!({"id":"t","state":"done"})),
                (false, false)
            );
            assert_eq!(
                after(gate(), "open_task", json!({"id":"t"})),
                (false, false)
            );
        }
    }

    #[test]
    fn an_ask_makes_the_run_wait_and_is_not_a_return() {
        for args in [
            json!({"review":{"title":"Check"}}),
            json!({"questionnaire":{"question":"?"}}),
            json!({"text":"@Pat","review":{}}),
        ] {
            for gate in [task(), conversation()] {
                assert_eq!(
                    after(gate.clone(), "send_message", args.clone()),
                    (false, true),
                    "{args}"
                );
                assert_eq!(gate.push(""), None, "a waiting run is never forced");
            }
        }
        // Null review or questionnaire is not an ask.
        for args in [
            json!({"text":"hi","review":null}),
            json!({"text":"hi","questionnaire":null}),
        ] {
            assert_eq!(after(task(), "send_message", args.clone()), (false, false));
            assert_eq!(
                after(conversation(), "send_message", args.clone()),
                (true, false)
            );
        }
        // A review after returning still sets waiting (same as old return-enforcement.ts).
        let gate = task();
        gate.observe("edit_task", &json!({"id":"t","state":"done"}));
        gate.observe("send_message", &json!({"review":{"title":"Check"}}));
        assert!(gate.returned() && gate.waiting());
    }

    #[test]
    fn a_task_run_that_mentions_someone_waits_for_them() {
        for (text, waits) in [
            ("@codex read notes.txt", true),
            ("please, @0df16c29-e560 reply", true),
            ("mail tess@example.com", false),
            ("hello @Pat", true),
            ("@123 check", true),
            ("hi @Åsa", true),
            ("\u{feff}@Pat", true),
            ("\u{85}@Pat", false),
            ("test@Pat", false),
            ("hello @_bot", false),
            ("no one", false),
        ] {
            assert_eq!(
                after(task(), "send_message", json!({"text":text})),
                (false, waits),
                "{text:?}"
            );
        }
        // Handing over ends the wait, and a mention after it starts none.
        let gate = task();
        gate.observe("send_message", &json!({"text":"@Pat look"}));
        gate.observe("edit_task", &json!({"id":"t","state":"done"}));
        assert!(gate.returned() && !gate.waiting());
        gate.observe("send_message", &json!({"text":"@Pat done"}));
        assert!(!gate.waiting());
    }

    #[test]
    fn an_answer_ends_an_ask_and_any_message_ends_a_mention() {
        let gate = task();
        gate.observe("send_message", &json!({"questionnaire":{}}));
        assert_eq!(gate.resumed(false), None, "a message leaves the ask open");
        assert!(gate.waiting());
        assert_eq!(gate.resumed(true), Some(Wait::Ask));
        assert!(!gate.waiting());
        // Nothing arrived after all.
        gate.restore(Some(Wait::Ask));
        assert!(gate.waiting());

        let gate = task();
        gate.observe("send_message", &json!({"text":"@Pat?"}));
        assert_eq!(gate.resumed(false), Some(Wait::Mention));
        assert!(!gate.waiting());
        assert_eq!(gate.resumed(false), None, "not waiting");
    }

    #[test]
    fn two_reminders_and_an_answer_gives_two_more() {
        let gate = task();
        assert!(gate.push("").is_some());
        assert!(gate.push("").is_some());
        assert_eq!(gate.push(""), None);
        gate.observe("send_message", &json!({"review":{}}));
        gate.resumed(true);
        assert!(gate.push("").is_some());
        gate.observe("edit_task", &json!({"id":"t","state":"done"}));
        assert_eq!(gate.push(""), None, "returned");
    }

    #[test]
    fn the_reminder_says_the_old_words() {
        assert_eq!(
            task().push(TOOL_PREFIX).unwrap(),
            "You have not yet returned your work to HyperIdle. Before this turn can end you must call mcp__hyperidle__edit_task (with id \"t\" — your task — and either state \"done\" when it is finished, or ownerAgentId set to whoever carries it on). Call it now. If you need a person's review or answer first, call `mcp__hyperidle__send_message` with a `review` (or a `questionnaire` for a question) and wait for the reply; a plain message does not wait for an answer."
        );
        assert_eq!(
            conversation().push(TOOL_PREFIX).unwrap(),
            "You have not yet returned your work to HyperIdle. Before this turn can end you must call mcp__hyperidle__send_message (send your result to a thread). Call it now."
        );
        assert_eq!(
            detached().push(TOOL_PREFIX).unwrap(),
            "You have not yet returned your work to HyperIdle. Before this turn can end you must call exactly one of: edit_task (hand the task to another agent by setting its owner), or send_message (send your result to a thread). Choose the one that fits and call it now."
        );
    }

    #[test]
    fn return_status_counts_as_a_reminder_and_names_the_tools_bare() {
        let gate = task();
        let first = gate.status();
        assert_eq!(first["returned"], false);
        assert_eq!(first["exempt"], false);
        assert_eq!(first["forceCount"], 0);
        assert_eq!(first["budgetLeft"], 2);
        let message = first["forceMessage"].as_str().unwrap();
        assert!(message.contains("you must call edit_task (with id \"t\""));
        assert!(!message.contains("mcp__"));
        let second = gate.status();
        assert_eq!(
            (&second["forceCount"], &second["budgetLeft"]),
            (&1.into(), &1.into())
        );
        let spent = gate.status();
        assert_eq!(spent["forceMessage"], Value::Null);
        assert_eq!(spent["budgetLeft"], 0);

        let gate = conversation();
        gate.observe("send_message", &json!({"text":"done"}));
        assert_eq!(gate.status()["forceMessage"], Value::Null);
        assert_eq!(gate.status()["returned"], true);

        let gate = task();
        gate.observe("send_message", &json!({"questionnaire":{}}));
        let waiting = gate.status();
        assert_eq!(waiting["forceMessage"], Value::Null);
        assert_eq!(waiting["forceCount"], 0);
        assert_eq!(waiting["budgetLeft"], 2);
        // Waiting call did not spend budget.
        gate.resumed(true);
        assert_eq!(gate.status()["forceCount"], 0);
    }

    #[test]
    fn the_hook_files_replace_what_was_there() {
        use std::os::unix::fs::PermissionsExt;
        let space = hyperidle_domain::temp::TempDir::new().unwrap();
        std::fs::create_dir(space.path().join(".claude")).unwrap();
        std::fs::write(
            space.path().join(".claude/settings.json"),
            format!("{{\"mine\":\"{}\"}}", "x".repeat(2000)),
        )
        .unwrap();
        // Left by an earlier run, even if non-executable.
        let old = space.path().join(".claude/return-check.sh");
        std::fs::write(&old, "x".repeat(2000)).unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
        install_hook(space.path(), "http://127.0.0.1:1/api/mcp", "Bearer abc").unwrap();
        let settings: Value = serde_json::from_str(
            &std::fs::read_to_string(space.path().join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            settings,
            json!({
                "hooks": {"Stop": [{"hooks": [{
                    "type": "command",
                    "command": ".claude/return-check.sh",
                    "bridgeUrl": "http://127.0.0.1:1/api/mcp",
                }]}]},
            })
        );
        assert_eq!(
            std::fs::metadata(space.path().join(".claude"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        let script = space.path().join(".claude/return-check.sh");
        assert_eq!(
            std::fs::metadata(&script).unwrap().permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            std::fs::metadata(space.path().join(".claude/settings.json"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        // Pre-existing symlinks must be replaced, never followed, the folder's own too.
        let outside = space.path().join("outside");
        std::fs::write(&outside, "keep").unwrap();
        let link = space.path().join(".claude/return-check.sh");
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        install_hook(space.path(), "http://127.0.0.1:1/api/mcp", "Bearer def").unwrap();
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
        assert!(
            !std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );

        let sym_space = hyperidle_domain::temp::TempDir::new().unwrap();
        let out_dir = hyperidle_domain::temp::TempDir::new().unwrap();
        std::os::unix::fs::symlink(out_dir.path(), sym_space.path().join(".claude")).unwrap();
        install_hook(sym_space.path(), "http://127.0.0.1:1/api/mcp", "Bearer ghi").unwrap();
        assert!(!out_dir.path().join("return-check.sh").exists());
        assert!(!out_dir.path().join("settings.json").exists());
        assert!(
            !std::fs::symlink_metadata(sym_space.path().join(".claude"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::metadata(sym_space.path().join(".claude"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );

        // A folder open to others is closed to them.
        std::fs::set_permissions(
            sym_space.path().join(".claude"),
            std::fs::Permissions::from_mode(0o777),
        )
        .unwrap();
        install_hook(sym_space.path(), "http://127.0.0.1:1/api/mcp", "Bearer jkl").unwrap();
        assert_eq!(
            std::fs::metadata(sym_space.path().join(".claude"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
}
