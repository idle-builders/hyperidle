use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};
#[test]
fn refresh_visible_files_and_keep_notes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("agent");
    let mut bundle = json!({"kind":"task","documents":[
{"id":"doc_12345678","title":"Road map","body":"parent","version":3,"scopeKind":"team","slot":"ordinary","format":"markdown"},
{"id":"doc_12345678z","title":"A.html","body":"leaf","version":2,"scopeKind":"team","slot":"ordinary","format":"html","parentChain":[{"id":"doc_12345678","title":"Road map","version":3,"scopeKind":"team"}]},
{"id":"doc_12345678x","title":"Rule","slot":"rule","body":"Always"},
{"id":"skill","title":"Run it","slot":"skill","body":"Instructions"},
{"id":"person","title":"Person","slot":"agent_file","agentBindingId":"p","body":"Read me"},
{"id":"me","title":"Bot","slot":"agent_file","agentBindingId":"bot","body":"Self"},
{"id":"prompt","slot":"prompt","body":"Prompt"}],"handoverNotes":"start"});
    let write = |bundle: &Value, resume| {
        materialize(
            &root,
            "session",
            "bot",
            "now",
            bundle,
            "task.id: abc",
            resume,
        )
        .unwrap()
    };
    let people = write(&bundle, false);
    assert!(people.contains("knowledge/people/Person_"));
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join(".fabric/manifest.json")).unwrap()).unwrap();
    let items = &manifest["items"];
    assert_eq!(items.as_object().unwrap().len(), 5);
    assert_eq!(items["person"]["preserveParent"], true);
    assert_eq!(items["doc_12345678"]["source_path"], "knowledge/Road_map");
    assert_eq!(
        fs::read_to_string(root.join("knowledge/Road_map/index.md")).unwrap(),
        "parent"
    );
    let leaf = items["doc_12345678z"]["source_path"].as_str().unwrap();
    assert_ne!(leaf, "knowledge/Road_map/A_12345678.html");
    assert_eq!(fs::read_to_string(root.join(leaf)).unwrap(), "leaf");
    assert_eq!(
        fs::metadata(root.join("context/session.toon"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o444
    );
    for dir in [".agents", ".claude"] {
        assert!(root.join(dir).join("skills/Run_it/SKILL.md").is_file())
    }
    assert_eq!(
        fs::read_to_string(root.join("work/task-notes.md")).unwrap(),
        "start"
    );
    fs::write(root.join("work/task-notes.md"), "keep").unwrap();
    fs::write(root.join("work/artifacts/edit"), "keep").unwrap();
    for dir in [".agents", ".claude"] {
        let local = root.join(dir).join("skills/local");
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("SKILL.md"), "custom").unwrap();
    }
    bundle["documents"] = json!([]);
    write(&bundle, true);
    for dir in [".agents", ".claude"] {
        assert_eq!(
            fs::read_to_string(root.join(dir).join("skills/local/SKILL.md")).unwrap(),
            "custom"
        );
    }
    assert_eq!(
        fs::read_to_string(root.join("work/task-notes.md")).unwrap(),
        "keep"
    );
    assert!(root.join("work/artifacts/edit").exists());
    for path in [
        leaf,
        ".agents/skills/Run_it/SKILL.md",
        ".claude/skills/Run_it/SKILL.md",
    ] {
        assert!(!root.join(path).exists())
    }
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "ok").unwrap();
    fs::remove_dir_all(root.join("knowledge")).unwrap();
    symlink(&outside, root.join("knowledge")).unwrap();
    write(&bundle, false);
    assert!(!outside.join("rules").exists());
    assert_eq!(fs::read_to_string(outside.join("keep")).unwrap(), "ok");
}
#[test]
fn includes_explicit_notes_and_refs() {
    let v = json!({"kind":"task","task":{"id":"a","title":"test"},"handoverNotes":"resume"});
    assert!(crate::task_prompt::section(&v,&json!({"taskNotes":" test ","taskReferences":["a","b"]})).ends_with("## Explicit references\n\n- a\n- b\n\n## Task notes\n\ntest\n\n## Handover notes\n\nresume"));
}
#[test]
fn prepares_bounded_turn_and_resumes() {
    let temp = tempfile::tempdir().unwrap();
    let mut lease = crate::queue::Lease {
        id: "r".into(),
        token: "t".into(),
        agent: "agent".into(),
        stream: "task:t".into(),
        task: Some("t".into()),
        attempt: 0,
        server_session: None,
        previous_error: None,
        payload: json!({"contextBundle":{"kind":"task","task":{"id":"t","title":"Ship","description":"d".repeat(100000)},"documents":[{"id":"doc","title":"Handbook","body":"large".repeat(50000)}]},"agentConfig":{"persona":"Helper"},"transcript":[{"senderId":"p","senderName":"Pat","payload":"{\"text\":\"test message\"}"}]}),
    };
    let prompt = prepare(temp.path(), "id", "now", &lease).unwrap();
    assert!(
        prompt.contains("Your task (t): Ship")
            && prompt.contains("test message")
            && prompt.len() < 30000
    );
    let file = fs::read_to_string(temp.path().join("AGENTS.md")).unwrap();
    assert!(
        file.contains("Helper") && file.contains("mcp__hyperidle__edit_task") && file.len() < 50000
    );
    assert_eq!(
        file,
        fs::read_to_string(temp.path().join("CLAUDE.md")).unwrap()
    );
    lease.payload["resume"] =
        json!({"decision":"answer","answer":{"option":"Beta"},"harnessSessionId":"x"});
    assert!(
        prepare(temp.path(), "id2", "now", &lease)
            .unwrap()
            .contains("Beta")
    );
}

#[test]
fn non_task_turn_replaces_stale_generated_files_and_writes_session_toon() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("space");

    let task_lease = crate::queue::Lease {
        id: "r1".into(),
        token: "t1".into(),
        agent: "bot".into(),
        stream: "task:t1".into(),
        task: Some("t1".into()),
        attempt: 0,
        server_session: None,
        previous_error: None,
        payload: json!({
            "contextBundle": {
                "kind": "task",
                "task": {"id": "t1", "title": "Stale Task Title", "description": "Old task body", "state": "in_progress", "doneWhen": [], "reasons": []},
                "ancestors": [],
                "agent": {"id": "bot", "name": "Bot", "role": "builder"},
                "team": {"id": "team-1", "name": "Alpha"},
                "documents": [
                    {"id": "doc-old", "title": "Old Doc", "body": "old body", "slot": "ordinary", "format": "markdown", "version": 1, "scopeKind": "team", "parentChain": []},
                    {"id": "skill-old", "title": "Old Skill", "body": "old skill", "slot": "skill", "format": "markdown", "version": 1, "scopeKind": "team"}
                ],
                "handoverNotes": "initial notes"
            },
            "agentConfig": {"persona": "Helper", "teamId": "team-1"}
        }),
    };
    prepare(&root, "sess-1", "2026-01-01T00:00:00Z", &task_lease).unwrap();
    assert!(
        fs::read_to_string(root.join("AGENTS.md"))
            .unwrap()
            .contains("Stale Task Title")
    );
    fs::write(root.join("work/task-notes.md"), "my active notes").unwrap();
    fs::write(root.join("work/artifacts/draft.txt"), "keep me").unwrap();

    // Next turn in the same space is a conversation (thread) turn, not a task turn.
    let thread_lease = crate::queue::Lease {
        id: "r2".into(),
        token: "t2".into(),
        agent: "bot".into(),
        stream: "thread:th-9".into(),
        task: None,
        attempt: 0,
        server_session: None,
        previous_error: None,
        payload: json!({
            "callingThreadId": "th-9",
            "contextBundle": {
                "kind": "thread",
                "documents": [
                    {"id": "doc-new", "title": "Fresh Thread Doc", "body": "fresh body", "slot": "ordinary", "format": "markdown", "version": 1, "scopeKind": "team", "parentChain": []},
                    {"id": "person-1", "title": "Tess", "body": "Prefers brevity", "slot": "agent_file", "agentBindingId": "u1", "format": "markdown", "version": 1, "scopeKind": "user"}
                ]
            },
            "agentConfig": {"persona": "Helper", "teamId": "team-1"},
            "transcript": [
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"Fresh question\"}"}
            ]
        }),
    };
    let prompt = prepare(&root, "sess-2", "2026-01-01T00:01:00Z", &thread_lease).unwrap();

    let agents_md = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    let claude_md = fs::read_to_string(root.join("CLAUDE.md")).unwrap();
    assert_eq!(agents_md, claude_md);
    assert!(agents_md.contains("mcp__hyperidle__send_message"));
    assert!(
        !agents_md.contains("Stale Task Title"),
        "stale task leaked into AGENTS.md:\n{agents_md}"
    );
    assert!(agents_md.contains("Working with people"));
    assert!(agents_md.contains("Fresh question"));
    assert!(agents_md.contains("edit_task"));
    assert!(!prompt.contains("\n\n\n\n"));

    let toon = fs::read_to_string(root.join("context/session.toon")).unwrap();
    assert!(
        toon.contains("session_id: sess-2")
            && toon.contains("agent_id: bot")
            && toon.contains("th-9"),
        "non-task session.toon missing session metadata:\n{toon}"
    );
    assert!(!toon.contains("Stale Task Title"));

    // Work files are preserved on non-task turns; old managed skill/doc are removed.
    assert_eq!(
        fs::read_to_string(root.join("work/task-notes.md")).unwrap(),
        "my active notes"
    );
    assert_eq!(
        fs::read_to_string(root.join("work/artifacts/draft.txt")).unwrap(),
        "keep me"
    );
    assert!(!root.join(".claude/skills/Old_Skill/SKILL.md").exists());
    assert!(!root.join(".agents/skills/Old_Skill/SKILL.md").exists());
}

#[test]
fn transcript_filters_redacted_edits_notices_html_and_labels_authors() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("space");

    let mut lease = crate::queue::Lease {
        id: "r1".into(),
        token: "t1".into(),
        agent: "bot".into(),
        stream: "thread:th-1".into(),
        task: None,
        attempt: 0,
        server_session: None,
        previous_error: None,
        payload: json!({
            "callingThreadId": "th-1",
            "agentConfig": {"persona": "Helper"},
            "transcript": [
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"old draft before edit\"}"},
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"secret\",\"redacted\":true}"},
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "deletedAt": "2026-01-01T00:00:00Z", "payload": "{\"text\":\"deleted secret\"}"},
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"system notice\",\"notice\":{\"kind\":\"join\"}}"},
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"<html>app</html>\",\"format\":\"html\"}"},
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "review", "payload": "{\"text\":\"non plain\"}"},
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"   \"}"},
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"Tess (@u1, person) → Bot (@bot, agent) gave a verdict: approve\"}"},
                {"senderId": "bot", "senderName": "Bot", "senderIsAgent": true, "type": "plain", "payload": "{\"text\":\"On it.\"}"}
            ]
        }),
    };
    let prompt1 = prepare(&root, "s1", "now", &lease).unwrap();
    assert!(prompt1.contains("Tess (@u1, person): old draft before edit"));
    assert!(prompt1.contains("You: On it."));
    assert!(prompt1.contains("Tess (@u1, person) → Bot (@bot, agent) gave a verdict: approve"));
    assert!(
        !prompt1.contains("Tess (@u1, person): Tess (@u1, person)"),
        "double-labeled already-labeled line:\n{prompt1}"
    );
    for forbidden in [
        "secret",
        "deleted secret",
        "system notice",
        "<html>app</html>",
        "non plain",
    ] {
        assert!(
            !prompt1.contains(forbidden),
            "forbidden transcript content {forbidden:?} leaked:\n{prompt1}"
        );
    }

    // Message is edited before turn 2: stale text must vanish from both prompt and AGENTS.md/CLAUDE.md.
    lease.payload["transcript"] = json!([
        {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"edited final text\"}"}
    ]);
    let prompt2 = prepare(&root, "s2", "now", &lease).unwrap();
    let agents_md = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(prompt2.contains("Tess (@u1, person): edited final text"));
    assert!(!prompt2.contains("old draft before edit"));
    assert!(agents_md.contains("edited final text"));
    assert!(!agents_md.contains("old draft before edit"));

    // Conversation section itself (including header) must stay within 10,000 UTF-16 units.
    lease.payload["transcript"] = json!([
        {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": json!({"text": "x".repeat(20_000)}).to_string()}
    ]);
    let prompt3 = prepare(&root, "s3", "now", &lease).unwrap();
    let conv_start = prompt3.find("## Conversation").unwrap();
    assert!(prompt3[conv_start..].encode_utf16().count() <= 10_000);
}

#[test]
fn resume_preserves_work_without_harness_id_uses_verdict_wording_and_bounds_prompt() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("space");

    let mut lease = crate::queue::Lease {
        id: "r1".into(),
        token: "t1".into(),
        agent: "bot".into(),
        stream: "task:t1".into(),
        task: Some("t1".into()),
        attempt: 0,
        server_session: None,
        previous_error: None,
        payload: json!({
            "contextBundle": {
                "kind": "task",
                "task": {"id": "t1", "title": "Ship", "description": "Details", "state": "in_progress", "doneWhen": [], "reasons": []},
                "ancestors": [],
                "agent": {"id": "bot", "name": "Bot", "role": "builder"},
                "team": {"id": "team-1", "name": "Alpha"},
                "documents": [],
                "handoverNotes": "initial"
            },
            "agentConfig": {"persona": "Helper"},
            "transcript": [
                {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": "{\"text\":\"Check edge case\"}"}
            ]
        }),
    };
    prepare(&root, "s1", "now", &lease).unwrap();
    fs::write(root.join("work/task-notes.md"), "in-progress notes").unwrap();
    fs::write(root.join("work/artifacts/wip.txt"), "wip artifact").unwrap();

    // Fallback resume (resume object WITHOUT harnessSessionId) must still preserve work/!
    lease.payload["resume"] = json!({"decision": "approve", "note": "  Ship it  "});
    let approved = prepare(&root, "s2", "now", &lease).unwrap();
    assert_eq!(
        fs::read_to_string(root.join("work/task-notes.md")).unwrap(),
        "in-progress notes"
    );
    assert_eq!(
        fs::read_to_string(root.join("work/artifacts/wip.txt")).unwrap(),
        "wip artifact"
    );
    assert!(approved.contains("A human read the review you submitted and approved it. They added: \"Ship it\" Go ahead with what you proposed"));
    assert!(!approved.contains("Resume decision:"));

    // Decline wording
    lease.payload["resume"] =
        json!({"decision": "decline", "note": "Use streaming", "harnessSessionId": "h1"});
    let declined = prepare(&root, "s3", "now", &lease).unwrap();
    assert!(declined.contains("A human read the review you submitted and declined it. Their reason: \"Use streaming\" What was declined is the approach you proposed"));

    // Answer (text) and message wording
    lease.payload["resume"] =
        json!({"decision": "answer", "answer": {"text": "Keep v2"}, "harnessSessionId": "h1"});
    let answered = prepare(&root, "s4", "now", &lease).unwrap();
    assert!(answered.contains("A human answered the question you asked. They wrote: \"Keep v2\""));

    lease.payload["resume"] = json!({"decision": "message", "answer": {"text": "Tess (@u1, person) wrote in the conversation: ping"}, "harnessSessionId": "h1"});
    let messaged = prepare(&root, "s5", "now", &lease).unwrap();
    assert!(messaged.contains("Tess (@u1, person) wrote in the conversation: ping"));

    // Huge resume note + huge transcript + huge task stays bounded <= 18,000 UTF-16 units and keeps task context.
    lease.payload["resume"] =
        json!({"decision": "decline", "note": "n".repeat(40_000), "harnessSessionId": "h1"});
    lease.payload["transcript"] = json!([
        {"senderId": "u1", "senderName": "Tess", "senderIsAgent": false, "type": "plain", "payload": json!({"text": "m".repeat(20_000)}).to_string()}
    ]);
    lease.payload["contextBundle"]["task"]["description"] = json!("d".repeat(20_000));
    let bounded = prepare(&root, "s6", "now", &lease).unwrap();
    assert!(
        bounded.encode_utf16().count() <= 18_000,
        "resume prompt exceeded 18,000 UTF-16 units: {}",
        bounded.encode_utf16().count()
    );
    assert!(bounded.contains("## Conversation"));
    assert!(bounded.contains("## Task"));
}

#[test]
fn recovers_from_corrupt_manifest_readonly_dirs_symlinks_and_edge_titles() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("space");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("precious.md"), "do not touch").unwrap();

    // Seed corrupt manifest, read-only subdir inside context/, dangling work/artifacts symlink, and AGENTS.md symlink.
    fs::create_dir_all(root.join(".fabric")).unwrap();
    fs::write(root.join(".fabric/manifest.json"), "{not valid json").unwrap();
    fs::create_dir_all(root.join("context/locked")).unwrap();
    fs::write(root.join("context/locked/old.txt"), "old").unwrap();
    fs::set_permissions(
        root.join("context/locked"),
        fs::Permissions::from_mode(0o555),
    )
    .unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    symlink(
        temp.path().join("missing-target"),
        root.join("work/artifacts"),
    )
    .unwrap();
    symlink(outside.join("precious.md"), root.join("AGENTS.md")).unwrap();
    symlink(outside.join("precious.md"), root.join("CLAUDE.md")).unwrap();

    let long_title = format!("{}.md", "a".repeat(300));
    let lease = crate::queue::Lease {
        id: "r1".into(),
        token: "t1".into(),
        agent: "bot".into(),
        stream: "task:t1".into(),
        task: Some("t1".into()),
        attempt: 0,
        server_session: None,
        previous_error: None,
        payload: json!({
            "resume": {"decision": "approve", "harnessSessionId": "h1"},
            "contextBundle": {
                "kind": "task",
                "task": {"id": "t1", "title": "Ship", "description": "desc", "state": "in_progress", "doneWhen": [], "reasons": []},
                "ancestors": [{"id": "anc-1", "title": "Root Goal", "description": "Big picture", "doneWhen": []}],
                "agent": {"id": "bot", "name": "Bot", "role": "builder"},
                "team": {"id": "team-1", "name": "Alpha"},
                "documents": [
                    {"id": "d-long", "title": long_title, "body": "ok", "slot": "ordinary", "format": "markdown", "version": 1, "scopeKind": "team", "parentChain": []},
                    {"id": "d-nul", "title": "bad\0name.txt", "body": "ok2", "slot": "ordinary", "format": "markdown", "version": 1, "scopeKind": "team", "parentChain": []},
                    {"id": "d-empty-agent", "title": "Ghost", "body": "ignore", "slot": "agent_file", "agentBindingId": "", "format": "markdown", "version": 1, "scopeKind": "user"}
                ],
                "handoverNotes": null
            },
            "agentConfig": {"persona": "w".repeat(100_000)}
        }),
    };

    prepare(&root, "s1", "now", &lease).unwrap();
    assert_eq!(
        fs::read_to_string(outside.join("precious.md")).unwrap(),
        "do not touch"
    );
    assert!(!root.join("AGENTS.md").is_symlink());
    assert!(root.join("work/artifacts").is_dir());
    let agents_md = fs::read_to_string(root.join("AGENTS.md")).unwrap();
    assert!(
        agents_md.contains("**Task ID:** `t1`") && agents_md.contains("**Root Goal** (`anc-1`)"),
        "AGENTS.md missing Task ID or ancestor ID:\n{agents_md}"
    );
    assert!(
        agents_md.len() < 50_000,
        "AGENTS.md unbounded for wordless persona: {} bytes",
        agents_md.len()
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join(".fabric/manifest.json")).unwrap()).unwrap();
    assert!(manifest["items"].get("d-empty-agent").is_none());
    assert!(manifest["items"].get("d-long").is_some());
    assert!(manifest["items"].get("d-nul").is_some());
}

#[test]
fn task_prompt_handles_malformed_bundle_and_no_bundle_extras() {
    let malformed = json!({"kind": "task", "task": "not-an-object"});
    let bounded = crate::task_prompt::bound(&malformed);
    assert_eq!(bounded["task"], "not-an-object");

    let temp = tempfile::tempdir().unwrap();
    let lease = crate::queue::Lease {
        id: "r1".into(),
        token: "t1".into(),
        agent: "bot".into(),
        stream: "task:t-min".into(),
        task: Some("t-min".into()),
        attempt: 0,
        server_session: None,
        previous_error: None,
        payload: json!({
            "taskNotes": "   ",
            "taskReferences": ["depends on task: dep-1"]
        }),
    };
    let prompt = prepare(temp.path(), "s1", "now", &lease).unwrap();
    assert!(prompt.contains("depends on task: dep-1"));
    assert!(!prompt.ends_with("   "));
}
