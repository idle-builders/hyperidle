use crate::support;
use hyperidle_runner::{queue, spaces};
use postgres::{Client, NoTls};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn lease(agent: &str, task: Option<&str>, payload: Value) -> queue::Lease {
    queue::Lease {
        team: None,
        source_kind: "task".into(),
        source_id: "abc".into(),
        correlation: "{}".into(),
        id: "req".into(),
        token: "tok".into(),
        agent: agent.into(),
        stream: "stream".into(),
        task: task.map(str::to_owned),
        payload,
        attempt: 0,
        server_session: None,
        previous_error: None,
    }
}

fn prepare_db(name: &str) -> (support::Databases, Client) {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, name, hyperidle_storage::Store::Runner, "runner-db");
    let db = Client::connect(&local, NoTls).unwrap();
    (temp, db)
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn persistent_working_folders() {
    let (_temp, mut db) = prepare_db("spaces");
    let root = hyperidle_domain::temp::TempDir::new().unwrap();
    let at = "2026-01-01T00:00:00.000Z";
    let mut request = json!({"defaultAgentId":"bot","taskId":"abc","sourceId":"abc","sourceKind":"task","sourceCorrelation":{"taskId":"abc"},"streamId":"task:abc","agentConfig":{"name":"Eve / Test"}});
    queue::enqueue(&mut db, &request, "test", at).unwrap();
    let mut lease = queue::claim(&mut db, "runner", at, 5000, &[], &[])
        .unwrap()
        .unwrap();
    let space = spaces::resolve(&mut db, root.path(), &lease).unwrap();
    assert_eq!(space.path, root.path().join("Eve-Test/tasks/abc"));
    assert!(space.path.is_dir());
    lease.payload["agentConfig"]["name"] = json!("New name");
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &lease).unwrap().path,
        space.path
    );
    lease.agent = "two".into();
    lease.payload["agentConfig"]["name"] = json!("Eve / Test");
    let second = spaces::resolve(&mut db, root.path(), &lease).unwrap();
    assert_ne!(second.path, space.path);
    assert!(second.path.starts_with(root.path().join("Eve-Test-ad782e")));
    lease.task = None;
    lease.payload = json!({"agentConfig":{"name":"Codex for Pat","run":true,"program":"codex"},"callingThreadId":"thread"});
    lease.agent = "run".into();
    let run = spaces::resolve(&mut db, root.path(), &lease).unwrap();
    assert_eq!(run.harness.as_deref(), Some("codex"));
    assert_eq!(
        run.path,
        root.path().join("Claude-for-Pat/conversations/thread/run")
    );
    lease.payload["resume"] = json!({"sandboxPath":space.path});
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &lease).unwrap().path,
        space.path
    );
    request["taskId"] = json!("../escape");
    lease.task = Some("../escape".into());
    lease.payload = request;
    assert!(spaces::resolve(&mut db, root.path(), &lease).is_err());
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn config_persistence_and_program_selection() {
    let (_temp, mut db) = prepare_db("spaces_config");
    let root = hyperidle_domain::temp::TempDir::new().unwrap();

    // Regular agent without pinned harness defaults to claude-code in memory,
    // persists space_path, and leaves harness_type NULL in agent_run_config.
    let regular = lease(
        "regular",
        Some("t1"),
        json!({"agentConfig":{"name":"Codex for Pat","program":"codex"}}),
    );
    let resolved = spaces::resolve(&mut db, root.path(), &regular).unwrap();
    assert_eq!(resolved.harness, None);
    assert_eq!(resolved.login, "owner");
    assert_eq!(resolved.path, root.path().join("Codex-for-Pat/tasks/t1"));
    let row = db
        .query_one(
            "SELECT harness_type, space_path, login FROM agent_run_config WHERE agent_user_id=$1",
            &[&"regular"],
        )
        .unwrap();
    assert_eq!(row.get::<_, Option<String>>(0), None);
    assert_eq!(
        row.get::<_, Option<String>>(1).as_deref(),
        root.path().join("Codex-for-Pat").to_str()
    );
    assert_eq!(row.get::<_, String>(2), "owner");

    // Pre-existing config fields (harness_type, login, model_*) are preserved.
    let custom_space = root.path().join("Pinned-Space");
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id, harness_type, model_id, model_provider, model_options_json, space_path, login)
         VALUES($1, 'codex', 'o3', 'openai', '{\"effort\":\"high\"}', $2, 'own')",
        &[&"pinned", &custom_space.to_str().unwrap()],
    )
    .unwrap();
    let pinned_lease = lease(
        "pinned",
        None,
        json!({"agentConfig":{"name":"Ignored"},"callingThreadId":"th-1"}),
    );
    let pinned = spaces::resolve(&mut db, root.path(), &pinned_lease).unwrap();
    assert_eq!(pinned.harness.as_deref(), Some("codex"));
    assert_eq!(pinned.login, "own");
    assert_eq!(pinned.path, custom_space.join("conversations/th-1"));
    assert!(custom_space.is_dir());
    let row = db
        .query_one(
            "SELECT harness_type, model_id, model_provider, model_options_json, space_path, login
             FROM agent_run_config WHERE agent_user_id=$1",
            &[&"pinned"],
        )
        .unwrap();
    assert_eq!(row.get::<_, Option<String>>(0).as_deref(), Some("codex"));
    assert_eq!(row.get::<_, Option<String>>(1).as_deref(), Some("o3"));
    assert_eq!(row.get::<_, Option<String>>(2).as_deref(), Some("openai"));
    assert_eq!(
        row.get::<_, Option<String>>(3).as_deref(),
        Some("{\"effort\":\"high\"}")
    );
    assert_eq!(
        row.get::<_, Option<String>>(4).as_deref(),
        custom_space.to_str()
    );
    assert_eq!(row.get::<_, String>(5), "own");

    // Two runs for the same owner share one space folder and persist each run's harness_type.
    let run_codex = lease(
        "run-1",
        None,
        json!({"agentConfig":{"name":"Codex for Pat","run":true,"program":"codex"},"callingThreadId":"th-2"}),
    );
    let r1 = spaces::resolve(&mut db, root.path(), &run_codex).unwrap();
    assert_eq!(r1.harness.as_deref(), Some("codex"));
    assert_eq!(
        r1.path,
        root.path().join("Claude-for-Pat/conversations/th-2/run-1")
    );

    let run_claude = lease(
        "run-2",
        None,
        json!({"agentConfig":{"name":"Claude for Pat","run":true,"program":"claude"},"callingThreadId":"th-2"}),
    );
    let r2 = spaces::resolve(&mut db, root.path(), &run_claude).unwrap();
    assert_eq!(r2.harness.as_deref(), Some("claude-code"));
    assert_eq!(
        r2.path,
        root.path().join("Claude-for-Pat/conversations/th-2/run-2")
    );

    // Unknown or missing program on a run falls back to claude-code and persists it.
    let run_unknown = lease(
        "run-3",
        Some("t-run"),
        json!({"agentConfig":{"name":"Other for Pat","run":true,"program":"unknown"},"callingThreadId":"th-2"}),
    );
    let r3 = spaces::resolve(&mut db, root.path(), &run_unknown).unwrap();
    assert_eq!(r3.harness.as_deref(), Some("claude-code"));
    // taskId takes priority over callingThreadId even for runs.
    assert_eq!(r3.path, root.path().join("Claude-for-Pat/tasks/t-run"));

    for (agent, expected_harness) in [
        ("run-1", "codex"),
        ("run-2", "claude-code"),
        ("run-3", "claude-code"),
    ] {
        let row = db
            .query_one(
                "SELECT harness_type, space_path FROM agent_run_config WHERE agent_user_id=$1",
                &[&agent],
            )
            .unwrap();
        assert_eq!(
            row.get::<_, Option<String>>(0).as_deref(),
            Some(expected_harness)
        );
        assert_eq!(
            row.get::<_, Option<String>>(1).as_deref(),
            root.path().join("Claude-for-Pat").to_str()
        );
    }

    // Existing harness_type on a run agent is not overwritten by a differing cfg.program.
    let run_again = lease(
        "run-2",
        None,
        json!({"agentConfig":{"name":"Codex for Pat","run":true,"program":"codex"},"callingThreadId":"th-2"}),
    );
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &run_again)
            .unwrap()
            .harness
            .as_deref(),
        Some("claude-code")
    );

    // Empty-string harness_type / space_path in DB are treated as unset and normalized.
    db.execute(
        "INSERT INTO agent_run_config(agent_user_id, harness_type, space_path) VALUES($1, '', '')",
        &[&"empty-strings"],
    )
    .unwrap();
    let norm = spaces::resolve(
        &mut db,
        root.path(),
        &lease(
            "empty-strings",
            Some("t-norm"),
            json!({"agentConfig":{"name":"Normalized"}}),
        ),
    )
    .unwrap();
    assert_eq!(norm.harness, None);
    assert_eq!(norm.path, root.path().join("Normalized/tasks/t-norm"));
    let row = db
        .query_one(
            "SELECT harness_type, space_path FROM agent_run_config WHERE agent_user_id=$1",
            &[&"empty-strings"],
        )
        .unwrap();
    assert_eq!(row.get::<_, Option<String>>(0), None);
    assert_eq!(
        row.get::<_, Option<String>>(1).as_deref(),
        root.path().join("Normalized").to_str()
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn working_folder_routing_resume_and_cleanup() {
    let (_temp, mut db) = prepare_db("spaces_routing");
    let root = hyperidle_domain::temp::TempDir::new().unwrap();

    // TS-baked thread run shape (contextBundle.kind == "thread" without agentConfig.run)
    // gets a per-agent subfolder under conversations/<callingThreadId>/<agentId>.
    let thread_run = lease(
        "run-thread",
        None,
        json!({
            "agentConfig": {"name": "Claude for Sam"},
            "callingThreadId": "th-9",
            "contextBundle": {"kind": "thread", "documents": []}
        }),
    );
    let resolved = spaces::resolve(&mut db, root.path(), &thread_run).unwrap();
    assert_eq!(
        resolved.path,
        root.path()
            .join("Claude-for-Sam/conversations/th-9/run-thread")
    );

    // Resume creates both the resumed working folder AND the agent's persisted space_path dir.
    let resumed_dir = root.path().join("existing-resume-dir");
    let run_resume = lease(
        "run-resume",
        None,
        json!({
            "agentConfig": {"name": "Codex for Nova", "run": true, "program": "codex"},
            "resume": {"sandboxPath": resumed_dir}
        }),
    );
    let r = spaces::resolve(&mut db, root.path(), &run_resume).unwrap();
    assert_eq!(r.path, resumed_dir);
    assert!(resumed_dir.is_dir());
    assert!(root.path().join("Claude-for-Nova").is_dir());

    // Recreates a previously persisted space_path directory even on a resume turn.
    fs::remove_dir_all(root.path().join("Claude-for-Nova")).unwrap();
    assert!(!root.path().join("Claude-for-Nova").exists());
    let r_again = spaces::resolve(&mut db, root.path(), &run_resume).unwrap();
    assert_eq!(r_again.path, resumed_dir);
    assert!(root.path().join("Claude-for-Nova").is_dir());

    // Invalid resume paths and invalid ids fail before writing DB rows or creating directories.
    let bad_cases = [
        lease(
            "bad-rel-resume",
            Some("t1"),
            json!({"agentConfig":{"name":"Bad1"},"resume":{"sandboxPath":"relative/path"}}),
        ),
        lease(
            "bad-dotdot-resume",
            Some("t1"),
            json!({"agentConfig":{"name":"Bad2"},"resume":{"sandboxPath": root.path().join("a/../escape")}}),
        ),
        lease(
            "bad-type-resume",
            Some("t1"),
            json!({"agentConfig":{"name":"Bad3"},"resume":{"sandboxPath": 123}}),
        ),
        lease(
            "bad-nul-resume",
            Some("t1"),
            json!({"agentConfig":{"name":"Bad4"},"resume":{"sandboxPath":"/tmp/a\0b"}}),
        ),
        lease(
            "../bad-agent",
            Some("t1"),
            json!({"agentConfig":{"name":"Bad5"}}),
        ),
        lease(
            "bad-empty-task",
            Some(""),
            json!({"agentConfig":{"name":"Bad6"}}),
        ),
        lease("bad-no-route", None, json!({"agentConfig":{"name":"Bad7"}})),
        lease(
            "bad-thread",
            None,
            json!({"agentConfig":{"name":"Bad8"},"callingThreadId":"th/bad"}),
        ),
    ];
    let task_ids = ["task/bad", r"task\bad", ".", ".."].map(|id| {
        lease(
            "bad-task",
            Some(id),
            json!({"agentConfig":{"name":"Bad task"}}),
        )
    });
    let thread_ids = ["", "thread/bad", "."].map(|id| {
        lease(
            "bad-thread",
            None,
            json!({"agentConfig":{"name":"Bad thread"},"callingThreadId":id}),
        )
    });
    for bad in bad_cases.iter().chain(&task_ids).chain(&thread_ids) {
        assert!(
            matches!(
                spaces::resolve(&mut db, root.path(), bad),
                Err(spaces::Error::Invalid(_))
            ),
            "expected Invalid for agent {}",
            bad.agent
        );
        let count: i64 = db
            .query_one(
                "SELECT count(*) FROM agent_run_config WHERE agent_user_id=$1",
                &[&bad.agent],
            )
            .unwrap()
            .get(0);
        assert_eq!(count, 0, "invalid lease wrote config for {}", bad.agent);
    }

    // Fixed deriveWorkingFolder wording matches the old app.
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &bad_cases[5])
            .err()
            .unwrap()
            .to_string(),
        "deriveWorkingFolder: taskId must not be empty"
    );
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &bad_cases[6])
            .err()
            .unwrap()
            .to_string(),
        "deriveWorkingFolder: session has no taskId, callingThreadId, or resumeSandboxPath"
    );
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &bad_cases[7])
            .err()
            .unwrap()
            .to_string(),
        "deriveWorkingFolder: callingThreadId must not contain path separators"
    );

    // Empty root fails with Invalid.
    assert!(matches!(
        spaces::resolve(
            &mut db,
            Path::new(""),
            &lease(
                "empty-root",
                Some("t1"),
                json!({"agentConfig":{"name":"Ok"}})
            )
        ),
        Err(spaces::Error::Invalid(_))
    ));

    // Empty string resume.sandboxPath falls back to taskId (matching TS falsy check).
    let empty_resume = lease(
        "empty-resume",
        Some("t-fallback"),
        json!({"agentConfig":{"name":"Fallback"},"resume":{"sandboxPath":""}}),
    );
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &empty_resume)
            .unwrap()
            .path,
        root.path().join("Fallback/tasks/t-fallback")
    );

    // If resume target creation fails after reserve() created a new space folder,
    // the orphaned space folder is removed so the next valid call claims the clean name.
    let blocking_file = root.path().join("not-a-dir");
    fs::write(&blocking_file, b"x").unwrap();
    let failing_resume = lease(
        "cleanup-agent",
        Some("t1"),
        json!({"agentConfig":{"name":"CleanSpace"},"resume":{"sandboxPath": blocking_file}}),
    );
    assert!(matches!(
        spaces::resolve(&mut db, root.path(), &failing_resume),
        Err(spaces::Error::Io(_))
    ));
    assert!(
        !root.path().join("CleanSpace").exists(),
        "failed resolve leaked reserved space dir"
    );
    let recovered = lease(
        "cleanup-agent",
        Some("t1"),
        json!({"agentConfig":{"name":"CleanSpace"}}),
    );
    assert_eq!(
        spaces::resolve(&mut db, root.path(), &recovered)
            .unwrap()
            .path,
        root.path().join("CleanSpace/tasks/t1")
    );

    // When both <slug> and <slug>-<sha1> already exist, resolve errors without persisting.
    let first = lease("coll-a", Some("t1"), json!({"agentConfig":{"name":"Dup"}}));
    spaces::resolve(&mut db, root.path(), &first).unwrap();
    let second = lease("two", Some("t1"), json!({"agentConfig":{"name":"Dup"}}));
    fs::create_dir(root.path().join("Dup-ad782e")).unwrap();
    let err = spaces::resolve(&mut db, root.path(), &second)
        .err()
        .unwrap();
    assert!(matches!(err, spaces::Error::Io(_)));
    assert_eq!(
        err.to_string(),
        format!(
            "No free directory for 'Dup' under '{}'",
            root.path().display()
        )
    );
    let count: i64 = db
        .query_one(
            "SELECT count(*) FROM agent_run_config WHERE agent_user_id='two'",
            &[],
        )
        .unwrap()
        .get(0);
    assert_eq!(count, 0);
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn slug_edge_cases_match_agent_space_name() {
    let (_temp, mut db) = prepare_db("spaces_slugs");

    let long_70 = "a".repeat(70);
    let long_64 = "a".repeat(64);
    let split_surrogate = format!("{}🚀b", "a".repeat(63));
    let exact_63 = "a".repeat(63);
    let fit_surrogate = format!("{}🚀", "a".repeat(62));
    let thirty_three_emojis = "🚀".repeat(33);
    let thirty_two_emojis = "🚀".repeat(32);

    let cases: Vec<(&str, bool, &str)> = vec![
        ("", false, "agent"),
        ("   ", false, "agent"),
        ("---", false, "agent"),
        ("/\\<>:\"|?*", false, "agent"),
        ("a\tb", false, "ab"),
        ("a\nb", false, "ab"),
        ("a\u{0000}b", false, "ab"),
        ("a\u{0085}b", false, "ab"),
        ("\u{0085} a \u{0085}", false, "a"),
        ("a\u{00a0}b", false, "a-b"),
        ("a\u{feff}b", false, "a-b"),
        ("\u{feff} a \u{feff}", false, "a"),
        ("a\u{2028}b", false, "a-b"),
        ("\0  -foo-  \0", false, "foo"),
        ("  /  Foo  /  ", false, "Foo"),
        ("a - b", false, "a---b"),
        ("a-  -b", false, "a---b"),
        (&long_70, false, &long_64),
        (&split_surrogate, false, &exact_63),
        (&fit_surrogate, false, &fit_surrogate),
        (&thirty_three_emojis, false, &thirty_two_emojis),
        ("Codex for Pat", true, "Claude-for-Pat"),
        ("Codex for Pat", false, "Codex-for-Pat"),
        ("My Bot for Pat", true, "My-Bot-for-Pat"),
        (" for Pat", true, "for-Pat"),
        ("Codex for ", true, "Claude-for"),
        ("Codex for Pat for Bob", true, "Claude-for-Pat-for-Bob"),
        ("  Codex for Pat", true, "Codex-for-Pat"),
    ];

    for (idx, (name, run, expected)) in cases.into_iter().enumerate() {
        let root = hyperidle_domain::temp::TempDir::new().unwrap();
        let agent = format!("slug-{idx}");
        let l = lease(
            &agent,
            Some("t1"),
            json!({"agentConfig": {"name": name, "run": run}}),
        );
        let space = spaces::resolve(&mut db, root.path(), &l).unwrap();
        assert_eq!(
            space.path,
            root.path().join(expected).join("tasks/t1"),
            "slug mismatch for name={name:?} run={run}"
        );
    }
}
