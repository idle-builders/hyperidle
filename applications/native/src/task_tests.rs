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

#[test]
fn document_failure_is_isolated_from_tasks_form_and_conversation_drafts() {
    use crate::{local::Connection, reader::Reader};
    use std::fs;

    let profile = std::env::temp_dir().join(crate::draft::new_key().unwrap());
    fs::create_dir(&profile).unwrap();
    let session = Session {
        link: Connection {
            workspace: "workspace".into(),
            boot: "boot".into(),
            port: 1,
            key: "test-key".into(),
        },
        user: "user".into(),
    };
    let draft = Record {
        text: "Unsent conversation draft".into(),
        key: None,
    };
    session.scope("thread").save(&profile, &draft).unwrap();

    let (commands, cmd_rx) = mpsc::channel();
    let existing_task = Task {
        id: "t1".into(),
        title: "Keep task".into(),
        owner_id: None,
        state: "accepted".into(),
        need: None,
        review_message_id: None,
    };
    let mut state = State {
        navigation: Default::default(),
        messages: Default::default(),
        profile: profile.clone(),
        status: Ok(session.clone()),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: Some(commands),
        updates: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader::test_thread(),
        composer: Default::default(),
        delivery: None,
        you: Default::default(),
        tasks: Panel {
            thread: Some("thread".into()),
            tasks_loaded: true,
            storage_ready: true,
            teams: vec![Team {
                id: "team".into(),
                name: "Team".into(),
            }],
            programs: vec![Program::Codex],
            title: TextEdit::new("Draft title"),
            brief: TextEdit::new("Draft brief"),
            criterion: TextEdit::new("Draft criterion"),
            tasks: vec![existing_task],
            detail: Some(Status {
                task: Task {
                    id: "t1".into(),
                    title: "Keep task".into(),
                    owner_id: None,
                    state: "accepted".into(),
                    need: None,
                    review_message_id: None,
                },
                latest_session: Ok(None),
            }),
            notice: Some("Existing task notice"),
            ..Panel::default()
        },
    };
    state.open_composer("thread");

    // Start a document load; verify task form remains submittable while documents are loading.
    state.documents_request(None);
    assert!(state.tasks.documents_pending.is_some());
    assert!(state.tasks.input().is_some());

    // Simulate worker returning Failure::Unavailable (e.g. auth/health failure or 401/500).
    let Command::Task(_, thread, Request::Documents(None), reply) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected document command");
    };
    assert_eq!(thread, "thread");
    reply.send(Err(Failure::Unavailable)).unwrap();
    assert!(state.poll_tasks());

    // Documents section reports failure and stays empty.
    assert!(state.tasks.documents.is_empty());
    assert!(!state.tasks.documents_loaded);
    assert!(state.tasks.documents_notice.is_some());

    // Tasks, task detail, task creation form drafts, task notice, and conversation draft stay intact.
    assert!(state.tasks.storage_ready);
    assert_eq!(state.tasks.tasks.len(), 1);
    assert!(state.tasks.detail.is_some());
    assert_eq!(state.tasks.title.text, "Draft title");
    assert_eq!(state.tasks.brief.text, "Draft brief");
    assert_eq!(state.tasks.criterion.text, "Draft criterion");
    assert_eq!(state.tasks.notice, Some("Existing task notice"));
    assert!(state.tasks.input().is_some());
    assert_eq!(session.scope("thread").load(&profile).unwrap(), Some(draft));

    // Load documents successfully, then fail a task list refresh: documents stay intact.
    state.documents_request(Some("doc-md".into()));
    let Command::Task(_, _, Request::Documents(Some(selected)), reply) = cmd_rx.try_recv().unwrap()
    else {
        panic!("expected document inspect command");
    };
    assert_eq!(selected, "doc-md");
    reply
        .send(Ok(Output::Documents(vec![
            task_api::Document {
                id: "doc-md".into(),
                title: "Trial wording".into(),
                format: "markdown".into(),
                status: "proposed".into(),
                body: Some("Plain markdown".into()),
                truncated: false,
            },
            task_api::Document {
                id: "doc-html".into(),
                title: "Widget".into(),
                format: "html".into(),
                status: "active".into(),
                body: None,
                truncated: false,
            },
        ])))
        .unwrap();
    assert!(state.poll_tasks());
    assert_eq!(state.tasks.documents.len(), 2);
    assert!(state.tasks.documents_loaded);
    assert_eq!(state.tasks.documents_notice, None);

    state.task_request(Request::List(None));
    let Command::Task(_, _, Request::List(None), reply) = cmd_rx.try_recv().unwrap() else {
        panic!("expected task list command");
    };
    reply.send(Err(Failure::Unavailable)).unwrap();
    assert!(state.poll_tasks());
    assert_eq!(state.tasks.documents.len(), 2);
    assert!(state.tasks.documents_loaded);

    // Inspecting a document that disappeared or turned HTML reports a notice and never leaks HTML.
    state.documents_request(Some("doc-html".into()));
    let Command::Task(_, _, Request::Documents(Some(_)), reply) = cmd_rx.try_recv().unwrap() else {
        panic!("expected html inspect check");
    };
    // While in flight, documents_loaded is false so empty state is not flashed.
    assert!(!state.tasks.documents_loaded);
    reply
        .send(Ok(Output::Documents(vec![task_api::Document {
            id: "doc-html".into(),
            title: "Widget".into(),
            format: "html".into(),
            status: "active".into(),
            body: None,
            truncated: false,
        }])))
        .unwrap();
    assert!(state.poll_tasks());
    assert_eq!(
        state.tasks.documents_notice,
        Some("That document is not plain Markdown and cannot be inspected here.")
    );

    fs::remove_dir_all(profile).unwrap();
}

#[test]
fn document_view_renders_plain_markdown_and_blocks_html_inspection() {
    use crate::reader::Reader;
    use rune::{Env, Runtime};

    let state = State {
        navigation: Default::default(),
        messages: Default::default(),
        profile: Default::default(),
        status: Err(""),
        notice: None,
        pending: false,
        name: Default::default(),
        company: Default::default(),
        commands: None,
        updates: None,
        find: Default::default(),
        conversation: Default::default(),
        reader: Reader::test_thread(),
        composer: Default::default(),
        delivery: None,
        you: Default::default(),
        tasks: Panel {
            thread: Some("thread".into()),
            documents_loaded: true,
            documents: vec![
                task_api::Document {
                    id: "md-1".into(),
                    title: "Trial wording".into(),
                    format: "markdown".into(),
                    status: "proposed".into(),
                    body: Some("No other message content".into()),
                    truncated: false,
                },
                task_api::Document {
                    id: "html-1".into(),
                    title: "Interactive app".into(),
                    format: "html".into(),
                    status: "active".into(),
                    body: None,
                    truncated: false,
                },
            ],
            ..Panel::default()
        },
    };
    let mut rt = Runtime::new(
        state,
        |s, _| view(s, col().w_full().h_full()),
        (720., 580.),
        Env::new(false, 2.),
    );
    rt.frame(1. / 60.);
    let keys: Vec<_> = rt.elements().iter().filter_map(|e| e.key.clone()).collect();
    assert!(keys.iter().any(|k| k == "thread-documents"));
    assert!(keys.iter().any(|k| k == "document-md-1"));
    assert!(keys.iter().any(|k| k == "document-body-md-1"));
    assert!(!keys.iter().any(|k| k == "document-html-1"));
    assert!(!keys.iter().any(|k| k == "document-body-html-1"));
}
