//! Derived task and conversation status.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Need {
    Stuck,
    Input,
    Review,
}

pub struct TaskMessage<'a> {
    pub kind: &'a str,
    pub resolved_at: Option<&'a str>,
}

pub struct ThreadMessage<'a> {
    pub kind: &'a str,
    pub sender_id: &'a str,
    pub sender_is_agent: bool,
    pub reviewer: Option<&'a str>,
}

/// Finished tasks need nothing. Open cards determine the need for active tasks.
pub fn compute_task_need(state: &str, messages: &[TaskMessage<'_>]) -> Option<Need> {
    match state {
        "done" | "killed" => return None,
        "blocked" => return Some(Need::Stuck),
        _ => {}
    }

    let mut need = None;
    for message in messages
        .iter()
        .filter(|message| message.resolved_at.is_none())
    {
        match message.kind {
            "questionnaire" => return Some(Need::Input),
            "review" => need = Some(Need::Review),
            _ => {}
        }
    }
    need
}

/// Derives what the open messages need from the viewer.
pub fn compute_thread_need(viewer: &str, open: &[ThreadMessage<'_>]) -> Option<Need> {
    let mut need = None;
    for message in open.iter().filter(|message| message.sender_id != viewer) {
        match message.kind {
            "questionnaire" if message.sender_is_agent => return Some(Need::Stuck),
            "questionnaire" => need = Some(Need::Input),
            "review"
                if need.is_none() && message.reviewer.is_none_or(|reviewer| reviewer == viewer) =>
            {
                need = Some(Need::Review);
            }
            _ => {}
        }
    }
    need
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_state_and_open_cards_determine_need() {
        let question = || TaskMessage {
            kind: "questionnaire",
            resolved_at: None,
        };
        let review = || TaskMessage {
            kind: "review",
            resolved_at: None,
        };
        let text = || TaskMessage {
            kind: "text",
            resolved_at: None,
        };
        let answered = || TaskMessage {
            resolved_at: Some(""),
            ..question()
        };
        let decided = || TaskMessage {
            resolved_at: Some("2026-01-01"),
            ..review()
        };

        for (label, state, messages, expected) in [
            ("done + open review", "done", vec![review()], None),
            ("done + open question", "done", vec![question()], None),
            ("killed + open question", "killed", vec![question()], None),
            ("killed + open review", "killed", vec![review()], None),
            ("blocked", "blocked", vec![], Some(Need::Stuck)),
            (
                "blocked + question",
                "blocked",
                vec![question()],
                Some(Need::Stuck),
            ),
            (
                "blocked + review",
                "blocked",
                vec![review()],
                Some(Need::Stuck),
            ),
            (
                "blocked precedes cards",
                "blocked",
                vec![question(), review()],
                Some(Need::Stuck),
            ),
            (
                "in_progress + question",
                "in_progress",
                vec![question()],
                Some(Need::Input),
            ),
            (
                "question before review",
                "in_progress",
                vec![question(), review()],
                Some(Need::Input),
            ),
            (
                "review before question",
                "in_progress",
                vec![review(), question()],
                Some(Need::Input),
            ),
            ("review state alone", "review", vec![], None),
            (
                "in_progress + review",
                "in_progress",
                vec![review()],
                Some(Need::Review),
            ),
            ("in_progress empty", "in_progress", vec![], None),
            ("proposed empty", "proposed", vec![], None),
            ("accepted empty", "accepted", vec![], None),
            (
                "accepted + question",
                "accepted",
                vec![question()],
                Some(Need::Input),
            ),
            ("hold empty", "hold", vec![], None),
            ("hold + review", "hold", vec![review()], Some(Need::Review)),
            ("open non-card", "in_progress", vec![text()], None),
            ("answered question", "in_progress", vec![answered()], None),
            ("decided review", "in_progress", vec![decided()], None),
            (
                "answered question + open review",
                "in_progress",
                vec![answered(), review()],
                Some(Need::Review),
            ),
            ("review state decided", "review", vec![decided()], None),
            (
                "review state later round open",
                "review",
                vec![decided(), review()],
                Some(Need::Review),
            ),
        ] {
            assert_eq!(compute_task_need(state, &messages), expected, "{label}");
        }
    }

    #[test]
    fn thread_open_cards_determine_need_for_viewer() {
        let agent_question = || ThreadMessage {
            kind: "questionnaire",
            sender_id: "agent",
            sender_is_agent: true,
            reviewer: None,
        };
        let person_question = || ThreadMessage {
            sender_id: "maya",
            sender_is_agent: false,
            ..agent_question()
        };
        let review = || ThreadMessage {
            kind: "review",
            ..agent_question()
        };
        let text = || ThreadMessage {
            kind: "text",
            ..person_question()
        };

        for (label, open, expected) in [
            ("empty", vec![], None),
            ("non-card", vec![text()], None),
            ("agent question", vec![agent_question()], Some(Need::Stuck)),
            (
                "person question",
                vec![person_question()],
                Some(Need::Input),
            ),
            ("open review", vec![review()], Some(Need::Review)),
            (
                "own agent question",
                vec![ThreadMessage {
                    sender_id: "me",
                    ..agent_question()
                }],
                None,
            ),
            (
                "own person question",
                vec![ThreadMessage {
                    sender_id: "me",
                    ..person_question()
                }],
                None,
            ),
            (
                "own unassigned review",
                vec![ThreadMessage {
                    sender_id: "me",
                    sender_is_agent: false,
                    ..review()
                }],
                None,
            ),
            (
                "own self-named review",
                vec![ThreadMessage {
                    sender_id: "me",
                    reviewer: Some("me"),
                    ..review()
                }],
                None,
            ),
            (
                "own question does not mask other review",
                vec![
                    ThreadMessage {
                        sender_id: "me",
                        ..agent_question()
                    },
                    review(),
                ],
                Some(Need::Review),
            ),
            (
                "review for viewer",
                vec![ThreadMessage {
                    reviewer: Some("me"),
                    ..review()
                }],
                Some(Need::Review),
            ),
            (
                "review for someone else",
                vec![ThreadMessage {
                    reviewer: Some("maya"),
                    ..review()
                }],
                None,
            ),
            (
                "review for someone else alongside review for viewer",
                vec![
                    ThreadMessage {
                        reviewer: Some("maya"),
                        ..review()
                    },
                    ThreadMessage {
                        reviewer: Some("me"),
                        ..review()
                    },
                ],
                Some(Need::Review),
            ),
            (
                "stuck wins when last",
                vec![review(), person_question(), agent_question()],
                Some(Need::Stuck),
            ),
            (
                "stuck wins when first",
                vec![agent_question(), person_question(), review()],
                Some(Need::Stuck),
            ),
            (
                "input beats earlier review",
                vec![review(), person_question()],
                Some(Need::Input),
            ),
            (
                "input beats later review",
                vec![person_question(), review()],
                Some(Need::Input),
            ),
        ] {
            assert_eq!(compute_thread_need("me", &open), expected, "{label}");
        }
    }
}
