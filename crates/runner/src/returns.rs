use crate::{Run, Turn};
use serde_json::Value;
use std::{
    future::Future,
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use tokio_util::sync::CancellationToken;

#[derive(Default, Clone)]
pub(crate) struct Gate(Arc<AtomicBool>);

fn mentions(text: &str) -> bool {
    text.split(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
        .any(|w| {
            w.strip_prefix('@')
                .and_then(|s| s.chars().next())
                .is_some_and(char::is_alphanumeric)
        })
}

fn merge_usage(previous: Option<Value>, next: Option<Value>) -> Option<Value> {
    let mut merged = serde_json::Map::new();
    for usage in [previous, next] {
        if let Some(Value::Object(map)) = usage {
            for (key, value) in map {
                let Some(n) = value.as_u64() else {
                    continue;
                };
                let sum = merged
                    .get(&key)
                    .and_then(Value::as_u64)
                    .unwrap_or_default()
                    .saturating_add(n);
                merged.insert(key, sum.into());
            }
        }
    }
    (!merged.is_empty()).then_some(Value::Object(merged))
}

#[derive(Debug)]
pub(crate) struct NotReturned {
    pub usage: Option<Value>,
}
impl std::fmt::Display for NotReturned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Program ended without returning work to HyperIdle")
    }
}
impl std::error::Error for NotReturned {}

/// The program failed, but only after it had handed the work in.
#[derive(Debug)]
pub(crate) struct Returned;
impl std::fmt::Display for Returned {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Program failed after returning work to HyperIdle")
    }
}
impl std::error::Error for Returned {}

impl Gate {
    pub(crate) fn observe(&self, name: &str, args: &Value, task: Option<&str>, agent: &str) {
        let task = task.filter(|id| !id.is_empty());
        let accepted = match name {
            "edit_task" => {
                task.is_some_and(|id| args["id"] == id)
                    && (args["state"] == "done"
                        || args["startRun"] == true
                        || args.get("ownerAgentId").is_some_and(|o| {
                            o.is_null() || o.as_str().is_some_and(|s| !s.is_empty() && s != agent)
                        }))
            }
            "send_message" => {
                task.is_none()
                    || !args["review"].is_null()
                    || !args["questionnaire"].is_null()
                    || args["text"].as_str().is_some_and(mentions)
            }
            _ => false,
        };
        if accepted {
            self.0.store(true, Ordering::Release)
        }
    }
    pub(crate) fn satisfied(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    fn reminder(&self, task: Option<&str>, n: usize) -> Option<String> {
        if self.satisfied() || n >= 2 {
            return None;
        }
        Some(match task.filter(|id| !id.is_empty()) {
            Some(id) => format!(
                "Return your work to HyperIdle. Call mcp__hyperidle__edit_task with id {id:?} and state \"done\" if finished, or set ownerAgentId to hand it over. If you need an answer first, use mcp__hyperidle__send_message with a review or questionnaire."
            ),
            None => {
                "Return your result to the conversation using mcp__hyperidle__send_message.".into()
            }
        })
    }
    pub(crate) async fn run_with<F, Fut>(
        &self,
        task: Option<&str>,
        prompt: &str,
        resume: Option<&str>,
        cancel: CancellationToken,
        mut turn_fn: F,
    ) -> io::Result<Turn>
    where
        F: FnMut(String, Option<String>, CancellationToken) -> Fut,
        Fut: Future<Output = io::Result<Turn>>,
    {
        let task = task.filter(|id| !id.is_empty());
        let mut turn =
            turn_fn(prompt.to_owned(), resume.map(str::to_owned), cancel.clone()).await?;
        for n in 0..2 {
            if self.satisfied() {
                return Ok(turn);
            }
            if cancel.is_cancelled() {
                return Err(crate::turn_error(
                    io::ErrorKind::Interrupted,
                    "Turn cancelled",
                    turn.usage,
                ));
            }
            let Some(message) = self.reminder(task, n) else {
                break;
            };
            let mut next = match turn_fn(message, Some(turn.id.clone()), cancel.clone()).await {
                Ok(next) => next,
                Err(err) => {
                    let merged = merge_usage(turn.usage, crate::error_usage(&err).cloned());
                    return Err(crate::turn_error(err.kind(), err.to_string(), merged));
                }
            };
            next.usage = merge_usage(turn.usage, next.usage);
            if crate::context_text::trim(&next.text).is_empty()
                && !crate::context_text::trim(&turn.text).is_empty()
            {
                next.text = turn.text;
            }
            turn = next;
        }
        if self.satisfied() {
            Ok(turn)
        } else if cancel.is_cancelled() {
            Err(crate::turn_error(
                io::ErrorKind::Interrupted,
                "Turn cancelled",
                turn.usage,
            ))
        } else {
            Err(io::Error::other(NotReturned { usage: turn.usage }))
        }
    }
    pub(crate) async fn run(
        &self,
        run: Run<'_>,
        task: Option<&str>,
        prompt: &str,
        resume: Option<&str>,
        cancel: CancellationToken,
    ) -> io::Result<Turn> {
        let run = &run;
        self.run_with(
            task,
            prompt,
            resume,
            cancel,
            |prompt, resume, cancel| async move {
                run.turn(&prompt, resume.as_deref(), cancel).await
            },
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn task_return_requires_own_done_or_handover() {
        for (name, args, accepted) in [
            ("edit_task", json!({"id":"other","state":"done"}), false),
            (
                "edit_task",
                json!({"state":"done","ownerAgentId":"b"}),
                false,
            ),
            ("edit_task", json!({"id":"t","ownerAgentId":"a"}), false),
            ("edit_task", json!({"id":"t","ownerAgentId":""}), false),
            ("edit_task", json!({"id":"t","ownerAgentId":123}), false),
            ("edit_task", json!({"id":"t","startRun":false}), false),
            ("edit_task", json!({"id":"t","state":"review"}), false),
            ("edit_task", json!({"id":"t","appendNote":"done"}), false),
            ("edit_task", json!(null), false),
            ("open_task", json!({"id":"t","state":"done"}), false),
            ("send_message", json!({"text":"posted"}), false),
            (
                "send_message",
                json!({"text":"posted","review":null,"questionnaire":null}),
                false,
            ),
            ("send_message", json!({"text":"hello @Pat"}), true),
            ("send_message", json!({"text":"@123 check"}), true),
            ("send_message", json!({"text":"hi @Åsa"}), true),
            ("send_message", json!({"text":"\u{feff}@Pat"}), true),
            ("send_message", json!({"text":"\u{85}@Pat"}), false),
            ("send_message", json!({"text":"test@Pat"}), false),
            ("send_message", json!({"text":"hello @_bot"}), false),
            ("send_message", json!({"review":{"title":"Check"}}), true),
            ("send_message", json!({"questionnaire":{}}), true),
            ("edit_task", json!({"id":"t","state":"done"}), true),
            ("edit_task", json!({"id":"t","ownerAgentId":null}), true),
            ("edit_task", json!({"id":"t","startRun":true}), true),
            ("edit_task", json!({"id":"t","ownerAgentId":"b"}), true),
        ] {
            let gate = Gate::default();
            gate.observe(name, &args, Some("t"), "a");
            assert_eq!(gate.satisfied(), accepted, "{name} {args}");
        }
    }

    #[test]
    fn conversation_needs_message_and_attempt_budget_is_bounded() {
        let gate = Gate::default();
        gate.observe("edit_task", &json!({"id":"t","state":"done"}), None, "a");
        assert!(!gate.satisfied());
        let convo_reminder = gate.reminder(None, 1).unwrap();
        assert!(convo_reminder.contains("mcp__hyperidle__send_message"));
        assert!(!convo_reminder.contains("mcp__hyperidle__edit_task"));
        assert!(gate.reminder(Some("abc"), 0).unwrap().contains("abc"));
        assert!(gate.reminder(Some("abc"), 2).is_none());
        gate.observe("send_message", &json!({"text":"hello"}), None, "a");
        assert!(gate.satisfied());
        assert!(gate.reminder(None, 0).is_none());
    }

    #[test]
    fn empty_task_id_behaves_as_conversation() {
        let gate = Gate::default();
        let reminder = gate.reminder(Some(""), 0).unwrap();
        assert!(reminder.contains("mcp__hyperidle__send_message"));
        assert!(!reminder.contains("mcp__hyperidle__edit_task"));
        gate.observe("edit_task", &json!({"id":"","state":"done"}), Some(""), "a");
        assert!(!gate.satisfied());
        gate.observe("send_message", &json!({"text":"hello"}), Some(""), "a");
        assert!(gate.satisfied());
    }

    #[test]
    fn merge_usage_handles_empty_none_malformed_and_overflow() {
        assert_eq!(merge_usage(None, None), None);
        assert_eq!(merge_usage(Some(json!({})), None), None);
        assert_eq!(
            merge_usage(Some(json!({"input": 10, "bad": "str"})), None),
            Some(json!({"input": 10}))
        );
        assert_eq!(
            merge_usage(
                Some(json!({"input": u64::MAX, "cachedInput": 3})),
                Some(json!({"input": 5, "output": 7, "cacheCreationInput": 2}))
            ),
            Some(json!({
                "input": u64::MAX,
                "output": 7,
                "cachedInput": 3,
                "cacheCreationInput": 2
            }))
        );
    }

    #[tokio::test]
    async fn run_satisfies_on_initial_turn_without_reminding() {
        let gate = Gate::default();
        let mut calls = Vec::new();
        let turn = gate
            .run_with(
                Some("task-1"),
                "initial prompt",
                Some("prior-sess"),
                CancellationToken::new(),
                |prompt, resume, _cancel| {
                    calls.push((prompt, resume));
                    let gate = gate.clone();
                    async move {
                        gate.observe(
                            "edit_task",
                            &json!({"id": "task-1", "state": "done"}),
                            Some("task-1"),
                            "bot",
                        );
                        Ok(Turn {
                            id: "sess-1".into(),
                            text: "Done".into(),
                            usage: Some(json!({"input": 10, "output": 4})),
                        })
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "initial prompt");
        assert_eq!(calls[0].1.as_deref(), Some("prior-sess"));
        assert_eq!(turn.id, "sess-1");
        assert_eq!(turn.text, "Done");
        assert_eq!(turn.usage, Some(json!({"input": 10, "output": 4})));
    }

    #[tokio::test]
    async fn run_resumes_same_session_up_to_two_reminders_and_accumulates_usage() {
        let gate = Gate::default();
        let mut seen = Vec::new();
        let turn = gate
            .run_with(
                Some("task-1"),
                "work on task-1",
                None,
                CancellationToken::new(),
                |prompt, resume, _cancel| {
                    let idx = seen.len();
                    seen.push((prompt, resume));
                    let gate = gate.clone();
                    async move {
                        match idx {
                            0 => Ok(Turn {
                                id: "sess-42".into(),
                                text: "Implemented fix and checked tests.".into(),
                                usage: Some(json!({"input": 100, "output": 20, "cachedInput": 5})),
                            }),
                            1 => Ok(Turn {
                                id: "sess-42".into(),
                                text: "".into(),
                                usage: None,
                            }),
                            2 => {
                                gate.observe(
                                    "edit_task",
                                    &json!({"id": "task-1", "ownerAgentId": "reviewer"}),
                                    Some("task-1"),
                                    "bot",
                                );
                                Ok(Turn {
                                    id: "sess-42".into(),
                                    text: "   ".into(),
                                    usage: Some(json!({
                                        "input": 30,
                                        "output": 8,
                                        "cacheCreationInput": 4
                                    })),
                                })
                            }
                            _ => unreachable!("must never exceed 2 reminders"),
                        }
                    }
                },
            )
            .await
            .unwrap();

        assert_eq!(seen.len(), 3);
        assert_eq!(seen[0].1, None);
        assert_eq!(seen[1].1.as_deref(), Some("sess-42"));
        assert!(seen[1].0.contains("task-1"));
        assert!(seen[1].0.contains("mcp__hyperidle__edit_task"));
        assert_eq!(seen[2].1.as_deref(), Some("sess-42"));
        assert_eq!(turn.id, "sess-42");
        assert_eq!(turn.text, "Implemented fix and checked tests.");
        assert_eq!(
            turn.usage,
            Some(json!({
                "input": 130,
                "output": 28,
                "cachedInput": 5,
                "cacheCreationInput": 4
            }))
        );
    }

    #[tokio::test]
    async fn run_stops_early_after_first_reminder_when_satisfied() {
        let gate = Gate::default();
        let mut count = 0usize;
        let turn = gate
            .run_with(
                None,
                "say hi",
                None,
                CancellationToken::new(),
                |_prompt, resume, _cancel| {
                    let idx = count;
                    count += 1;
                    let gate = gate.clone();
                    async move {
                        if idx == 1 {
                            assert_eq!(resume.as_deref(), Some("sess-convo"));
                            gate.observe("send_message", &json!({"text": "hi"}), None, "bot");
                        }
                        Ok(Turn {
                            id: "sess-convo".into(),
                            text: if idx == 0 { "draft" } else { "sent" }.into(),
                            usage: Some(json!({"input": 10, "output": 2})),
                        })
                    }
                },
            )
            .await
            .unwrap();
        assert_eq!(count, 2);
        assert_eq!(turn.text, "sent");
        assert_eq!(turn.usage, Some(json!({"input": 20, "output": 4})));
    }

    #[tokio::test]
    async fn run_exhausts_two_reminders_and_returns_typed_not_returned() {
        let gate = Gate::default();
        let mut resumes = Vec::new();
        let err = gate
            .run_with(
                Some("task-9"),
                "start",
                None,
                CancellationToken::new(),
                |_prompt, resume, _cancel| {
                    resumes.push(resume);
                    async move {
                        Ok(Turn {
                            id: "sess-nr".into(),
                            text: "no tool called".into(),
                            usage: Some(json!({"input": 5, "output": 1})),
                        })
                    }
                },
            )
            .await
            .unwrap_err();
        assert_eq!(
            resumes,
            vec![None, Some("sess-nr".into()), Some("sess-nr".into())]
        );
        assert!(
            err.get_ref().is_some_and(|cause| cause.is::<NotReturned>()),
            "expected typed NotReturned error, got: {err}"
        );
    }

    #[tokio::test]
    async fn run_respects_cancellation_and_errors_without_emitting_not_returned() {
        // 1. Cancelled right after initial turn -> does not start reminder 1, returns Interrupted.
        let gate = Gate::default();
        let cancel = CancellationToken::new();
        let mut calls = 0usize;
        let err = gate
            .run_with(
                Some("task-1"),
                "start",
                None,
                cancel.clone(),
                |_prompt, _resume, token| {
                    calls += 1;
                    async move {
                        token.cancel();
                        Ok(Turn {
                            id: "sess-c1".into(),
                            text: "stopped".into(),
                            usage: None,
                        })
                    }
                },
            )
            .await
            .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(!err.get_ref().is_some_and(|cause| cause.is::<NotReturned>()));

        // 2. Cancelled during final reminder -> returns Interrupted, not NotReturned.
        let gate = Gate::default();
        let cancel = CancellationToken::new();
        let mut calls = 0usize;
        let err = gate
            .run_with(
                Some("task-1"),
                "start",
                None,
                cancel.clone(),
                |_prompt, _resume, token| {
                    let idx = calls;
                    calls += 1;
                    async move {
                        if idx == 2 {
                            token.cancel();
                        }
                        Ok(Turn {
                            id: "sess-c2".into(),
                            text: "ok".into(),
                            usage: None,
                        })
                    }
                },
            )
            .await
            .unwrap_err();
        assert_eq!(calls, 3);
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(!err.get_ref().is_some_and(|cause| cause.is::<NotReturned>()));

        // 3. Crash error on initial turn propagates immediately without reminding.
        let gate = Gate::default();
        let mut calls = 0usize;
        let err = gate
            .run_with(
                Some("task-1"),
                "start",
                None,
                CancellationToken::new(),
                |_prompt, _resume, _token| {
                    calls += 1;
                    async move { Err(io::Error::other("boom")) }
                },
            )
            .await
            .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(err.to_string(), "boom");
    }
}
