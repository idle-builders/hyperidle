use super::*;

#[test]
fn only_task_done_means_finished() {
    let mut task = Task {
        id: "task".into(),
        title: "Draft".into(),
        state: "accepted".into(),
        owner_id: Some("agent".into()),
        need: None,
        review_message_id: None,
    };
    assert_eq!(task_label(&task), "Assigned · pickup unconfirmed");
    task.state = "in_progress".into();
    assert_eq!(task_label(&task), "In progress");
    task.need = Some("input".into());
    assert_eq!(task_label(&task), "Waiting for input");
    task.need = Some("review".into());
    assert_eq!(task_label(&task), "Waiting for review");
    task.state = "done".into();
    assert_eq!(task_label(&task), "Finished");
}

#[test]
fn pending_or_uncertain_creation_cannot_be_submitted() {
    let mut panel = Panel {
        storage_ready: true,
        ..Panel::default()
    };
    panel.teams.push(Team {
        id: "team".into(),
        name: "Team".into(),
    });
    panel.programs.push(Program::Codex);
    panel.title.text = "Title".into();
    panel.brief.text = "Brief".into();
    panel.criterion.text = "Criterion".into();
    assert!(panel.input().is_some());
    panel.uncertain = Some("Original request".into());
    assert!(panel.input().is_none());
}

#[test]
fn saved_attempt_blocks_creation_after_reopen() {
    use crate::local::Connection;
    use std::{fs, net::TcpListener};

    let profile = std::env::temp_dir().join(crate::draft::new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let session = Session {
        link: Connection {
            workspace: "workspace".into(),
            boot: "boot".into(),
            port: listener.local_addr().unwrap().port(),
            key: "test-key".into(),
        },
        user: "user".into(),
    };
    session
        .scope("task-creation:thread")
        .save(
            &profile,
            &Record {
                text: "Original request".into(),
                key: None,
            },
        )
        .unwrap();
    let output = Request::Create(Submission {
        team: "team".into(),
        program: Program::Codex,
        title: "Title".into(),
        brief: "Brief".into(),
        criterion: "Criterion".into(),
    })
    .run(&profile, &session, "thread");
    assert!(matches!(output, Ok(Output::Uncertain(record)) if record == "Original request"));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(matches!(
        Request::Dismiss.run(&profile, &session, "thread"),
        Ok(Output::Dismissed)
    ));
    assert_eq!(
        session
            .scope("task-creation:thread")
            .load(&profile)
            .unwrap(),
        None
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    fs::remove_dir_all(profile).unwrap();
}
