//! What nobody reads but the folder must still hold: no link a program left leads a write out of it.
use super::*;
use serde_json::json;
use std::os::unix::fs::{PermissionsExt, symlink};

fn lease(payload: Value) -> crate::queue::Lease {
    crate::queue::Lease {
        id: "r".into(),
        token: "t".into(),
        agent: "bot".into(),
        stream: "task:t".into(),
        task: Some("t".into()),
        team: None,
        source_kind: "task".into(),
        source_id: "t".into(),
        correlation: "{}".into(),
        payload,
        attempt: 0,
        server_session: None,
        previous_error: None,
    }
}

fn documents() -> Value {
    json!([
        {"id": "d-long", "title": format!("{}.md", "a".repeat(300)), "body": "long", "slot": "ordinary"},
        {"id": "d-nul", "title": "bad\0name.txt", "body": "nul", "slot": "ordinary"},
        {"id": "d-ghost", "title": "Ghost", "body": "ignore", "slot": "agent_file", "agentBindingId": ""},
        {"id": "d-dots", "title": "..", "body": "dots", "slot": "skill"},
        {"id": "d-child", "title": "Child", "body": "child", "slot": "ordinary",
         "parentChain": [{"id": "d-parent", "title": "Parent"}]},
        {"id": "d-rule", "title": "Rule", "body": "rule", "slot": "rule"}
    ])
}

#[test]
fn links_and_locked_folders_left_behind_never_lead_a_write_outside() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = temp.path().join("space");
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("precious"), "do not touch").unwrap();

    fs::create_dir_all(root.join("context/locked")).unwrap();
    fs::write(root.join("context/locked/old"), "old").unwrap();
    let locked = fs::Permissions::from_mode(0o555);
    fs::set_permissions(root.join("context/locked"), locked).unwrap();
    fs::create_dir_all(root.join("work")).unwrap();
    symlink(&outside, root.join("work/artifacts")).unwrap();
    for file in ["AGENTS.md", "CLAUDE.md"] {
        symlink(outside.join("precious"), root.join(file)).unwrap();
    }

    let task = lease(json!({"contextBundle": {
        "kind": "task", "task": {"id": "t"}, "documents": documents()
    }}));
    prepare(&root, "s1", "now", &task).unwrap();

    // A run that is not a task run keeps the folder, links a program made and all.
    for linked in ["knowledge/Parent", "knowledge/rules", ".claude/skills"] {
        remove(&root.join(linked)).unwrap();
        symlink(&outside, root.join(linked)).unwrap();
    }
    let turn = lease(json!({"contextBundle": {"kind": "thread", "documents": documents()}}));
    prepare(&root, "s2", "now", &turn).unwrap();

    let left: Vec<_> = fs::read_dir(&outside)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["precious"]);
    assert_eq!(
        fs::read_to_string(outside.join("precious")).unwrap(),
        "do not touch"
    );
    assert!(!root.join("AGENTS.md").is_symlink());
    assert_eq!(
        fs::read_to_string(root.join("knowledge/Parent/index.md")).unwrap(),
        "# Parent\n"
    );
    assert!(root.join(".claude/skills/untitled/SKILL.md").is_file());
    let manifest: Value =
        serde_json::from_slice(&fs::read(root.join(".fabric/manifest.json")).unwrap()).unwrap();
    assert!(manifest["items"].get("d-ghost").is_none());
    assert!(manifest["items"].get("d-long").is_some());
    assert!(manifest["items"].get("d-nul").is_some());
}

#[test]
fn clean_write_remove_and_folder_never_touch_targets_through_links() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = temp.path().join("space");
    let outside = temp.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("task-notes.md"), "outside notes").unwrap();
    fs::write(outside.join("precious"), "do not touch").unwrap();

    fs::create_dir_all(&root).unwrap();
    // 1. Symlinked work/, context/, .fabric, knowledge/ on a task run with handoverNotes: null.
    for dir in ["work", "context", ".fabric", "knowledge"] {
        symlink(&outside, root.join(dir)).unwrap();
    }
    // Hardlinked AGENTS.md -> outside/precious must be unlinked and replaced, never overwritten in place.
    fs::hard_link(outside.join("precious"), root.join("AGENTS.md")).unwrap();
    // Dangling symlink at .claude/skills.
    fs::create_dir_all(root.join(".claude")).unwrap();
    symlink(outside.join("nonexistent"), root.join(".claude/skills")).unwrap();

    let task_no_notes = lease(json!({"contextBundle": {
        "kind": "task", "task": {"id": "t"}, "handoverNotes": null,
        "documents": [{"id": "s1", "title": "!!!", "body": "skill", "slot": "skill"}]
    }}));
    prepare(&root, "s1", "now", &task_no_notes).unwrap();
    assert_eq!(
        fs::read_to_string(outside.join("task-notes.md")).unwrap(),
        "outside notes"
    );
    assert_eq!(
        fs::read_to_string(outside.join("precious")).unwrap(),
        "do not touch"
    );
    assert!(root.join(".claude/skills/untitled/SKILL.md").is_file());

    // 2. Real work/ with symlinked work/task-notes.md and locked subdir containing symlink to outside.
    remove(&root.join("work/task-notes.md")).unwrap();
    symlink(outside.join("precious"), root.join("work/task-notes.md")).unwrap();
    fs::create_dir_all(root.join("work/locked")).unwrap();
    symlink(&outside, root.join("work/locked/out")).unwrap();
    fs::set_permissions(root.join("work/locked"), fs::Permissions::from_mode(0o555)).unwrap();
    prepare(&root, "s2", "now", &task_no_notes).unwrap();
    assert!(!root.join("work/task-notes.md").is_symlink());
    assert_eq!(
        fs::read_to_string(root.join("work/task-notes.md")).unwrap(),
        ""
    );

    // 3. Symlinked context/session.toon and .fabric/manifest.json on a non-task run (resume).
    remove(&root.join("context/session.toon")).unwrap();
    symlink(outside.join("precious"), root.join("context/session.toon")).unwrap();
    remove(&root.join(".fabric/manifest.json")).unwrap();
    symlink(outside.join("precious"), root.join(".fabric/manifest.json")).unwrap();
    let resume = lease(json!({"resume": {"decision": "approve"}}));
    prepare(&root, "s3", "now", &resume).unwrap();
    assert!(!root.join("context/session.toon").is_symlink());
    assert!(!root.join(".fabric/manifest.json").is_symlink());

    let toon = root.join("context/session.toon");
    fs::set_permissions(&toon, fs::Permissions::from_mode(0o444)).unwrap();
    prepare(&root, "session-resumed", "now", &resume).unwrap();
    assert!(
        fs::read_to_string(toon)
            .unwrap()
            .contains("session-resumed")
    );

    // Outside directory was never modified or deleted.
    let mut left: Vec<_> = fs::read_dir(&outside)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, ["precious", "task-notes.md"]);
    assert_eq!(
        fs::read_to_string(outside.join("precious")).unwrap(),
        "do not touch"
    );
    assert_eq!(
        fs::read_to_string(outside.join("task-notes.md")).unwrap(),
        "outside notes"
    );
}

#[test]
fn task_notes_preservation_empty_handover_and_about_suffix_collisions() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = temp.path().join("space");

    // 1. Task run with null handoverNotes keeps existing work/task-notes.md (including mtime),
    //    while wiping work/session-notes.md and work/artifacts/.
    fs::create_dir_all(root.join("work/artifacts")).unwrap();
    let notes_path = root.join("work/task-notes.md");
    fs::write(&notes_path, "Written last session").unwrap();
    let before_mtime = fs::metadata(&notes_path).unwrap().modified().unwrap();
    fs::write(root.join("work/session-notes.md"), "Old session notes").unwrap();
    fs::write(root.join("work/artifacts/draft.csv"), "a,b").unwrap();

    let about = |person: &str, body: &str| {
        json!({
            "id": format!("doc_af_{person}"),
            "title": "About Sam Lee",
            "body": body,
            "slot": "agent_file",
            "agentBindingId": person,
            "version": 1,
            "scopeKind": "user",
        })
    };
    let task_keep = lease(json!({"contextBundle": {
        "kind": "task", "task": {"id": "t"}, "handoverNotes": null,
        "documents": [
            about("b9bbd583-1111-4000-8000-000000000001", "first Sam"),
            about("c4e01a72-2222-4000-8000-000000000002", "second Sam"),
            about("b9bbd583-1111-4000-8000-000000000003", "same UUID prefix"),
            about("sam-4", "custom person ID"),
        ]
    }}));
    prepare(&root, "s1", "now", &task_keep).unwrap();
    assert_eq!(
        fs::read_to_string(&notes_path).unwrap(),
        "Written last session"
    );
    assert_eq!(
        fs::metadata(&notes_path).unwrap().modified().unwrap(),
        before_mtime
    );
    assert!(!root.join("work/session-notes.md").exists());
    assert!(!root.join("work/artifacts/draft.csv").exists());

    // All 4 colliding About files get distinct 8-char alphanumeric suffixes.
    let mut people_files: Vec<String> = fs::read_dir(root.join("knowledge/people"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    people_files.sort();
    assert_eq!(people_files.len(), 4);
    assert!(people_files.contains(&"About_Sam_Lee_b9bbd583.md".to_owned()));
    assert!(people_files.contains(&"About_Sam_Lee_c4e01a72.md".to_owned()));

    // 2. Empty-string handoverNotes ("", not null) overwrites existing task-notes.md.
    let task_empty = lease(json!({"contextBundle": {
        "kind": "task", "task": {"id": "t"}, "handoverNotes": "", "documents": []
    }}));
    prepare(&root, "s2", "now", &task_empty).unwrap();
    assert_eq!(fs::read_to_string(&notes_path).unwrap(), "");

    // 3. Knowledge correlation field order matches old session-request schema.
    assert_eq!(
        context_text::correlation(
            r#"{"scopeId":"s","teamId":"t","action":"review","knowledgeItemId":"k"}"#
        ),
        r#"{"knowledgeItemId":"k","action":"review","teamId":"t","scopeId":"s"}"#
    );
}

#[test]
fn each_kind_of_document_lands_where_it_belongs_and_nowhere_else() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let turn = lease(json!({"contextBundle": {"kind": "thread", "documents": [
        {"id": "p", "title": "Persona", "body": "told in the prompt", "slot": "prompt"},
        {"id": "mine", "title": "About me", "body": "mine", "slot": "agent_file", "agentBindingId": "bot"},
        {"id": "theirs", "title": "About Sam", "body": "theirs", "slot": "agent_file", "agentBindingId": "sam"},
        {"id": "skill", "title": "Deploy", "body": "steps", "slot": "skill"},
        {"id": "rule", "title": "Rule", "body": "rule", "slot": "rule"},
        {"id": "plain", "title": "Note", "body": "note", "slot": "ordinary"}
    ]}}));
    prepare(temp.path(), "s", "now", &turn).unwrap();

    let manifest: Value =
        serde_json::from_slice(&fs::read(temp.path().join(".fabric/manifest.json")).unwrap())
            .unwrap();
    let mut written: Vec<_> = manifest["items"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, item)| {
            (
                id.as_str(),
                item["source_path"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    written.sort();
    let zones: Vec<_> = written
        .iter()
        .map(|(id, path)| (*id, path.rsplit_once('/').unwrap().0))
        .collect();
    assert_eq!(
        zones,
        [
            ("plain", "knowledge"),
            ("rule", "knowledge/rules"),
            ("skill", ".claude/skills/Deploy"),
            ("theirs", "knowledge/people"),
        ]
    );
    for dir in [".claude", ".agents"] {
        let skill = temp.path().join(dir).join("skills/Deploy/SKILL.md");
        assert_eq!(fs::read_to_string(skill).unwrap(), "steps");
    }
    for (folder, files) in [
        ("knowledge", 3),
        ("knowledge/people", 1),
        ("knowledge/rules", 1),
    ] {
        let found = fs::read_dir(temp.path().join(folder)).unwrap().count();
        assert_eq!(found, files, "{folder}");
    }
}

/// A repository the agent works in never takes what the runner put there as its own work.
#[test]
fn everything_written_into_a_working_folder_is_kept_out_of_git() {
    let temp = hyperidle_domain::temp::TempDir::new().unwrap();
    let root = temp.path().join("space");
    let task = lease(json!({"contextBundle": {
        "kind": "task", "task": {"id": "t"}, "documents": documents()
    }}));
    prepare(&root, "s1", "now", &task).unwrap();
    crate::returns::install_hook(&root, "http://127.0.0.1:1/api/mcp", "Bearer t").unwrap();

    let mut kept: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| !crate::mounts::SCAFFOLDING.contains(&name.as_str()))
        .collect();
    kept.sort();
    assert_eq!(kept, Vec::<String>::new());
}
