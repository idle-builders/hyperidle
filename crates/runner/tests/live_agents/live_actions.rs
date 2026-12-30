use hyperidle_runner::CancellationToken;
use hyperidle_runner::{Bridge, Program, Run, actions::Actions};
use std::{sync::Arc, time::Duration};
use tokio_postgres::NoTls;

#[tokio::test]
#[ignore = "local only, requires both signed-in programs and disposable PostgreSQL"]
async fn read_work_through_mcp() {
    assert!(std::env::var_os("CI").is_none());
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let connect = || async {
        let (db, io) = tokio_postgres::connect(&url, NoTls).await.unwrap();
        tokio::spawn(io);
        db.batch_execute("SET search_path=pg_temp").await.unwrap();
        db
    };
    let local = Arc::new(connect().await);
    local.batch_execute("CREATE TEMP TABLE agent_runner_keys(agent_id text PRIMARY KEY,agent_key text,moved_away int); INSERT INTO agent_runner_keys VALUES ('bot','local-test',0)").await.unwrap();
    let remote = connect().await;
    remote.batch_execute("CREATE TEMP TABLE users(id text,key_hash text);INSERT INTO users VALUES ('bot',encode(sha256('local-test'),'hex'));
create temp table tasks(id text, team_id text, owner_agent_id text, title text, description text, state text, dependencies text, thread_id text, notes text, created_at text, updated_at text, outcome_verdict text, outcome_recorded_at text, outcome_recorded_by text, parent_task_id text, tokens_actual_json text, source_document_id text, completed_at text, outcome_summary text, position integer, done_when text, reasons text, paused text, started_by text, description_format text, workflow_id text, review_message_id text, archived_at text, workflow_step_id text);
 ").await.unwrap();
    let title:String=remote.query_one("INSERT INTO tasks(id,state,title,team_id,created_at,updated_at) VALUES ('proof','accepted','PROOF'||left(gen_random_uuid()::text,8),'t','2026','2026') RETURNING title",&[]).await.unwrap().get(0);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = hyperidle_server::router(
        hyperidle_server::Inbox::new(Arc::new(tokio::sync::RwLock::new(remote))),
        "deployment",
        "1",
    )
    .unwrap();
    let server = tokio::spawn(async move { hyperidle_server::serve(listener, app).await });
    for program in [Program::Claude, Program::Codex] {
        let actions =
            Actions::new(local.clone(), addr, "bot", "session", Some("proof"), None).unwrap();
        assert_eq!(
            actions
                .call("search_tasks", serde_json::json!({"ids":["proof"]}))
                .await
                .unwrap()[0]["title"],
            title
        );
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        let bridge = Bridge::start(actions).await.unwrap();
        let run = Run {
            program,
            space: dir.path(),
            bridge: &bridge,
            agent: &Default::default(),
        };
        let result=tokio::time::timeout(Duration::from_secs(100),run.turn("Use only the hyperidle search_tasks MCP tool with ids [\"proof\"]. Reply with the exact title of that task and nothing else. Do not access files or change anything.",None,CancellationToken::new())).await.unwrap().unwrap();
        assert_eq!(result.text.trim(), title);
        bridge.stop().await;
    }
    server.abort();
}
