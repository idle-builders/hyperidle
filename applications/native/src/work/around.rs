//! Shift.tsx `useAround` and attached-reads.ts `readAsks`: the documents of a task and its parts,
//! and the open questions and reviews at them. Read again each time the task is, and shown once
//! all of it is here.
use super::{ids, rows, task_page};
use crate::{load::Load, reader::object, reader::string};
use serde_json::Value;

#[derive(Default)]
pub(crate) struct Around {
    round: Option<Round>,
    pub(crate) documents: Vec<Value>,
    /// Each open ask with the part it is shown at.
    pub(crate) asks: Vec<(String, Value)>,
}

struct Round {
    /// The parts that need a person, with their conversation.
    needy: Vec<(String, String)>,
    documents: Load,
    threads: Vec<(String, Load)>,
}

impl Around {
    /// Starts reading; what is under way is dropped.
    pub(super) fn read(
        &mut self,
        tree: &task_page::Tree<'_>,
        load: impl Fn(&'static str, Value) -> Load,
    ) {
        let all: Vec<&str> = tree
            .tasks()
            .iter()
            .filter_map(|t| string(t, "id"))
            .collect();
        let needy: Vec<(String, String)> = tree
            .tasks()
            .iter()
            .filter(|t| string(t, "need").is_some())
            .map(|t| {
                let of = |f| string(t, f).unwrap_or_default().to_owned();
                (of("id"), of("threadId"))
            })
            .collect();
        let mut threads: Vec<(String, Load)> = vec![];
        for (_, thread) in &needy {
            if !threads.iter().any(|(had, _)| had == thread) {
                let input = object([("id", thread.as_str().into())]);
                threads.push((thread.clone(), load("open_thread", input)));
            }
        }
        let parent = object([("kind", "task".into()), ("ids", ids(&all))]);
        let input = object([("parent", parent), ("limit", 500u64.into())]);
        self.round = Some(Round {
            needy,
            documents: load("search_documents", input),
            threads,
        });
    }

    pub(super) fn loads(&mut self) -> impl Iterator<Item = &mut Load> {
        self.round.iter_mut().flat_map(|r| {
            std::iter::once(&mut r.documents).chain(r.threads.iter_mut().map(|t| &mut t.1))
        })
    }

    /// Shows the round once every answer is in. A refused read counts as nothing there.
    pub(super) fn finish(&mut self) {
        let Some(round) = &mut self.round else {
            return;
        };
        if round.documents.pending() || round.threads.iter().any(|t| t.1.pending()) {
            return;
        }
        // A rejected Promise.all publishes neither half. A server refusal still answers.
        let unanswered = |load: &Load| load.data().is_none() && load.problem().is_none();
        if unanswered(&round.documents) || round.threads.iter().any(|(_, load)| unanswered(load)) {
            self.round = None;
            return;
        }
        let answer = |load: &Load| load.data().filter(|_| load.problem().is_none()).cloned();
        let found = answer(&round.documents);
        self.documents = rows(found.as_ref()).to_vec();
        let answers: Vec<(&str, Option<Value>)> = round
            .threads
            .iter()
            .map(|(thread, load)| (thread.as_str(), answer(load)))
            .collect();
        let mut open = vec![];
        for (task, thread) in &round.needy {
            let messages = answers
                .iter()
                .find(|(had, _)| had == thread)
                .and_then(|(_, data)| data.as_ref()?.get("messages"));
            for message in rows(messages) {
                if asked_at(message, task) {
                    open.push((task.as_str(), message));
                }
            }
        }
        self.asks = task_page::one_per_ask(&open)
            .into_iter()
            .map(|(task, message)| (task.to_owned(), message.clone()))
            .collect();
        self.round = None;
    }
}

/// Still open, and a question or a review for this task: a review that names no task hangs on
/// its thread's.
fn asked_at(message: &Value, task: &str) -> bool {
    let open = |f| message.get(f).is_some_and(Value::is_null);
    open("resolvedAt")
        && open("deletedAt")
        && match string(message, "type") {
            Some("questionnaire") => true,
            Some("review") => {
                let named = message.get("payload").and_then(|p| string(p, "taskId"));
                named.unwrap_or(task) == task
            }
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::json;

    #[test]
    fn a_review_hangs_on_the_task_it_names_and_only_open_asks_count() {
        let said = |more: &str| {
            json(&format!(r#"{{"resolvedAt":null,"deletedAt":null,{more}}}"#)).unwrap()
        };
        assert!(asked_at(
            &said(r#""type":"questionnaire","payload":{"taskId":"child"}"#),
            "a"
        ));
        assert!(asked_at(&said(r#""type":"review","payload":{}"#), "a"));
        assert!(asked_at(
            &said(r#""type":"review","payload":{"taskId":"a"}"#),
            "a"
        ));
        assert!(!asked_at(
            &said(r#""type":"review","payload":{"taskId":"b"}"#),
            "a"
        ));
        assert!(!asked_at(&said(r#""type":"text","payload":{}"#), "a"));
        let settled = r#"{"type":"questionnaire","resolvedAt":"now","deletedAt":null}"#;
        assert!(!asked_at(&json(settled).unwrap(), "a"));
    }

    #[test]
    fn an_unreadable_answer_keeps_the_last_complete_set_of_attachments() {
        use super::super::page_tests::{app, go, task, view};
        use super::super::tests::until;
        let mut live = app();
        live.answer("open_task", &view(&task("root", "", &[]), ""));
        live.answer(
            "search_documents",
            r#"[{"id":"doc","parentId":"root","title":"Spec","updatedAt":"2030-01-07T09:00:00Z"}]"#,
        );
        go(&mut live, "/work/root");
        until(&mut live, |live| live.shows("Spec"));
        live.answer("search_documents", "@500 Error\nnot json");
        live.rt.update(|s, _| s.changed("task:root"));
        until(&mut live, |live| {
            let open = live.rt.state.navigation.work.open.as_ref().unwrap();
            !open.view.pending() && open.around.round.is_none()
        });
        assert!(live.shows("Spec"));
    }
}
