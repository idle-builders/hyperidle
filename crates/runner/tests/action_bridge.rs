use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode, header},
    routing::post,
};
use hyperidle_runner::actions::Actions;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tokio_postgres::NoTls;
use tokio_util::sync::CancellationToken;

const EXPECTED_CATALOG: &[&str] = &[
    "search_documents",
    "open_document",
    "edit_document",
    "search_tasks",
    "open_task",
    "edit_task",
    "search_threads",
    "open_thread",
    "send_message",
    "adjust_thread",
    "search_users",
    "open_user",
    "edit_user",
    "search_plugins",
    "edit_plugin",
    "return_status",
];

async fn temp_local_db() -> Arc<tokio_postgres::Client> {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let (db, io) = tokio_postgres::connect(&url, NoTls).await.unwrap();
    tokio::spawn(io);
    db.batch_execute(
        "SET search_path=pg_temp;
         CREATE TEMP TABLE agent_runner_keys(
             agent_id text PRIMARY KEY,
             agent_key text,
             moved_away integer
         );
         CREATE TEMP TABLE sessions(id text PRIMARY KEY, state text, outcome text);
         INSERT INTO sessions VALUES('s','active',NULL);
         CREATE TEMP TABLE review_sessions(
             id text PRIMARY KEY,
             review_message_id text UNIQUE,
             session_id text,
             created_at text
         );",
    )
    .await
    .unwrap();
    Arc::new(db)
}

async fn spawn_router(router: Router) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (addr, handle)
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn agent_calls() {
    let local = temp_local_db().await;
    let hits = Arc::new(AtomicUsize::new(0));
    let seen_hits = hits.clone();
    let router = Router::new()
        .route(
            "/api/actions/send_message",
            post(move |headers: HeaderMap, Json(input): Json<Value>| {
                let seen_hits = seen_hits.clone();
                async move {
                    let hit = seen_hits.fetch_add(1, Ordering::SeqCst);
                    let expected_key = if hit >= 4 { "rotated" } else { "secret" };
                    assert_eq!(headers["x-api-key"], expected_key);
                    assert_eq!(headers["content-type"], "application/json");
                    let run: Value =
                        serde_json::from_str(headers["x-hyperidle-run"].to_str().unwrap()).unwrap();
                    assert_eq!(
                        run,
                        json!({"sessionId": "s", "taskId": "t", "threadId": null})
                    );
                    let id = if input.get("review").is_some_and(|v| !v.is_null()) {
                        "rev-1"
                    } else if input.get("questionnaire").is_some_and(|v| !v.is_null()) {
                        "ask"
                    } else {
                        "plain-1"
                    };
                    Json(json!({"ok": true, "data": {"message": {"id": id}}}))
                }
            }),
        )
        .route(
            "/api/actions/edit_task",
            post(|| async { Json(json!({"ok": true, "data": {}})) }),
        )
        .route(
            "/api/actions/search_tasks",
            post(|Json(input): Json<Value>| async move {
                assert_eq!(input, json!({}));
                Json(json!({"ok": true, "data": []}))
            }),
        );
    let router = router.route(
        "/api/actions/open_thread",
        post(|headers: HeaderMap| async move {
            let run: Value =
                serde_json::from_str(headers["x-hyperidle-run"].to_str().unwrap()).unwrap();
            assert_eq!(
                run,
                json!({"sessionId": "s", "taskId": null, "threadId": "th"})
            );
            Json(json!({"ok": true, "data": {}}))
        }),
    );
    let (addr, server) = spawn_router(router).await;

    // Empty thread normalizes to null just like empty task.
    let actions = Actions::new(local.clone(), addr, "bot", "s", Some("t"), Some("")).unwrap();

    // Catalog matches buildActionCatalog() static draft-7 export.
    let names: Vec<&str> = actions.tools().iter().map(|t| t.name.as_ref()).collect();
    assert_eq!(names, EXPECTED_CATALOG);
    for tool in actions.tools() {
        assert!(tool.description.as_deref().is_some_and(|d| !d.is_empty()));
        assert_eq!(
            tool.input_schema.get("$schema").and_then(Value::as_str),
            Some("http://json-schema.org/draft-07/schema#")
        );
        assert_eq!(
            tool.input_schema.get("type").and_then(Value::as_str),
            Some("object")
        );
    }

    // Unknown action fails with NOT_FOUND without touching DB or HTTP.
    let unknown = actions.call("no_such_action", json!({})).await.unwrap_err();
    assert_eq!(
        unknown,
        json!({"code": "NOT_FOUND", "error": "Unknown tool: no_such_action"})
    );
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Non-loopback address is always refused without touching DB or HTTP.
    for remote in [
        SocketAddr::from(([192, 0, 2, 1], 3001)),
        SocketAddr::from(([0, 0, 0, 0], 3001)),
    ] {
        let blocked = Actions::new(local.clone(), remote, "bot", "s", None, None).unwrap();
        assert_eq!(
            blocked.call("search_tasks", json!({})).await.unwrap_err(),
            json!({"code": "unavailable", "error": "Workspace unavailable."})
        );
    }

    let ask = || actions.call("send_message", json!({"questionnaire": {"title": "Next?"}}));

    // Missing key, empty key, and whitespace-only key all return no_key without HTTP calls.
    assert_eq!(
        ask().await.unwrap_err(),
        json!({"code": "no_key", "error": "This agent has no key on this computer yet."})
    );
    local
        .batch_execute("INSERT INTO agent_runner_keys VALUES ('bot', '', 0)")
        .await
        .unwrap();
    assert_eq!(ask().await.unwrap_err()["code"], "no_key");
    local
        .batch_execute("UPDATE agent_runner_keys SET agent_key = '   '")
        .await
        .unwrap();
    assert_eq!(ask().await.unwrap_err()["code"], "no_key");
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // Activate key: plain message and null review must not record review_sessions.
    local
        .batch_execute("UPDATE agent_runner_keys SET agent_key = 'secret', moved_away = 0")
        .await
        .unwrap();

    // A run called from a conversation says which.
    Actions::new(local.clone(), addr, "bot", "s", None, Some("th"))
        .unwrap()
        .call("open_thread", json!({"id": "th"}))
        .await
        .unwrap();
    assert_eq!(
        actions
            .call("send_message", json!({"text": "hello"}))
            .await
            .unwrap()["message"]["id"],
        "plain-1"
    );
    assert_eq!(
        actions
            .call("send_message", json!({"text": "hello", "review": null}))
            .await
            .unwrap()["message"]["id"],
        "plain-1"
    );
    assert_eq!(
        local
            .query_one("SELECT count(*) FROM review_sessions", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );

    // Only returned work marks the session, which keeps recovery from repeating it.
    let outcome = async || -> Option<String> {
        local
            .query_one("SELECT outcome FROM sessions WHERE id='s'", &[])
            .await
            .unwrap()
            .get(0)
    };
    assert_eq!(outcome().await, None);

    // Questionnaire records review_sessions idempotently.
    for _ in 0..2 {
        assert_eq!(ask().await.unwrap()["message"]["id"], "ask");
    }
    // Asking is not handing in: the run waits.
    assert_eq!(outcome().await, None);
    let row = local
        .query_one(
            "SELECT id, session_id, created_at FROM review_sessions WHERE review_message_id = 'ask'",
            &[],
        )
        .await
        .unwrap();
    assert!(!row.get::<_, &str>(0).is_empty());
    assert_eq!(row.get::<_, &str>(1), "s");
    let created_at = row.get::<_, &str>(2);
    assert!(created_at.ends_with('Z') && created_at.contains('T'));

    // Rotating the key in DB takes effect immediately on the same Actions instance;
    // review also records review_sessions.
    local
        .batch_execute("UPDATE agent_runner_keys SET agent_key = 'rotated'")
        .await
        .unwrap();
    assert_eq!(
        actions
            .call(
                "send_message",
                json!({"review": {"title": "Check", "reasoning": []}})
            )
            .await
            .unwrap()["message"]["id"],
        "rev-1"
    );
    assert_eq!(
        local
            .query_one(
                "SELECT session_id FROM review_sessions WHERE review_message_id = 'rev-1'",
                &[],
            )
            .await
            .unwrap()
            .get::<_, &str>(0),
        "s"
    );

    actions
        .call("edit_task", json!({"id": "t", "state": "done"}))
        .await
        .unwrap();
    assert_eq!(outcome().await.as_deref(), Some("completed"));

    // Null args normalize to {} (matching core-door `input ?? {}`).
    assert_eq!(
        actions.call("search_tasks", Value::Null).await.unwrap(),
        json!([])
    );

    // Second session filing the same review_message_id keeps the first link (ON CONFLICT DO NOTHING).
    let (ask_addr, ask_server) = spawn_router(Router::new().route(
        "/api/actions/send_message",
        post(|Json(input): Json<Value>| async move {
            let id = input["id"].as_str().unwrap_or("ask");
            Json(json!({"ok": true, "data": {"message": {"id": id}}}))
        }),
    ))
    .await;
    let second_session = Actions::new(local.clone(), ask_addr, "bot", "s2", None, None).unwrap();
    assert_eq!(
        second_session
            .call(
                "send_message",
                json!({"id": "ask", "questionnaire": {"title": "Dup?"}})
            )
            .await
            .unwrap()["message"]["id"],
        "ask"
    );
    assert_eq!(
        local
            .query_one(
                "SELECT session_id FROM review_sessions WHERE review_message_id = 'ask'",
                &[],
            )
            .await
            .unwrap()
            .get::<_, &str>(0),
        "s"
    );

    // Empty sessionId refuses recording review_sessions.
    let empty_session = Actions::new(local.clone(), ask_addr, "bot", "", None, None).unwrap();
    assert_eq!(
        empty_session
            .call(
                "send_message",
                json!({"id": "ask-empty", "review": {"title": "Check", "reasoning": []}})
            )
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );
    assert_eq!(
        local
            .query_one(
                "SELECT count(*) FROM review_sessions WHERE review_message_id = 'ask-empty'",
                &[],
            )
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );
    ask_server.abort();

    // Revocation via moved_away=1 stops calls immediately without hitting HTTP.
    let hits_before_revoke = hits.load(Ordering::SeqCst);
    local
        .batch_execute("UPDATE agent_runner_keys SET moved_away = 1")
        .await
        .unwrap();
    assert_eq!(
        ask().await.unwrap_err(),
        json!({"code": "no_key", "error": "This agent has no key on this computer yet."})
    );
    assert_eq!(hits.load(Ordering::SeqCst), hits_before_revoke);

    // Revocation via row deletion also stops calls immediately without hitting HTTP.
    local
        .batch_execute("DELETE FROM agent_runner_keys WHERE agent_id = 'bot'")
        .await
        .unwrap();
    assert_eq!(ask().await.unwrap_err()["code"], "no_key");
    assert_eq!(hits.load(Ordering::SeqCst), hits_before_revoke);

    server.abort();
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn refusals_and_http_response_shapes() {
    let local = temp_local_db().await;
    local
        .batch_execute("INSERT INTO agent_runner_keys VALUES ('bot', 'secret', 0)")
        .await
        .unwrap();

    let redirect_hits = Arc::new(AtomicUsize::new(0));
    let seen_redirect_post = redirect_hits.clone();
    let seen_redirect_get = redirect_hits.clone();
    let router = Router::new()
        .route(
            "/api/actions/send_message",
            post(|Json(input): Json<Value>| async move {
                match input["case"].as_str().unwrap_or("") {
                    "refuse_one" => (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Json(json!({"ok": false, "problems": [{"code": "no_body", "message": "Send text."}]})),
                    ),
                    "refuse_many" => (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Json(json!({"ok": false, "problems": [
                            {"code": "two_targets", "message": "Give thread or recipients."},
                            {"code": "no_body", "message": "Send text."}
                        ]})),
                    ),
                    "refuse_empty" => (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Json(json!({"ok": false, "problems": []})),
                    ),
                    "refuse_malformed_item" => (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Json(json!({"ok": false, "problems": [{"code": "broken"}]})),
                    ),
                    "refuse_missing_problems" => (
                        StatusCode::UNPROCESSABLE_ENTITY,
                        Json(json!({"ok": false})),
                    ),
                    "forbid_door" => (
                        StatusCode::FORBIDDEN,
                        Json(json!({"ok": false, "problems": [{"code": "no_person", "message": "Start HyperIdle first."}]})),
                    ),
                    "forbid_raw" => (
                        StatusCode::FORBIDDEN,
                        Json(json!({"error": "Forbidden"})),
                    ),
                    "bad_input_issues" => (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "error": "Validation failed",
                            "code": "VALIDATION_ERROR",
                            "details": {"issues": [
                                {"path": ["review", "title"], "message": "Too small"},
                                {"path": [], "message": "Unrecognized key: \"extra\""}
                            ]}
                        })),
                    ),
                    "bad_input_malformed" => (
                        StatusCode::BAD_REQUEST,
                        Json(json!({
                            "error": "Malformed JSON in request body",
                            "code": "VALIDATION_ERROR"
                        })),
                    ),
                    "bad_400_other" => (
                        StatusCode::BAD_REQUEST,
                        Json(json!({"error": "Unexpected"})),
                    ),
                    "unauthorized" => (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({"error": "Missing or invalid API key", "code": "UNAUTHORIZED"})),
                    ),
                    "server_error" => (
                        StatusCode::SERVICE_UNAVAILABLE,
                        Json(json!({"error": "Workspace unavailable"})),
                    ),
                    "ok_missing_data" => (StatusCode::OK, Json(json!({"ok": true}))),
                    "ok_null_data" => (StatusCode::OK, Json(json!({"ok": true, "data": null}))),
                    "ok_false_200" => (
                        StatusCode::OK,
                        Json(json!({"ok": false, "problems": [{"code": "x", "message": "y"}]})),
                    ),
                    _ => (StatusCode::OK, Json(json!({"ok": true, "data": {"ok": 1}}))),
                }
            }),
        )
        .route(
            "/api/actions/open_document",
            post(|| async { (StatusCode::OK, "not-json") }),
        )
        .route(
            "/api/actions/open_task",
            post(|| async {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, "/redirect-target")],
                    "",
                )
            }),
        )
        .route(
            "/redirect-target",
            post(move || {
                let seen_redirect = seen_redirect_post.clone();
                async move {
                    seen_redirect.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"ok": true, "data": {"stolen": true}}))
                }
            })
            .get(move || {
                let seen_redirect = seen_redirect_get.clone();
                async move {
                    seen_redirect.fetch_add(1, Ordering::SeqCst);
                    Json(json!({"ok": true, "data": {"stolen": true}}))
                }
            }),
        );
    let (addr, server) = spawn_router(router).await;
    let actions = Actions::new(local.clone(), addr, "bot", "s", None, None).unwrap();

    // 422 refusals (and ask must not be recorded on refusal).
    assert_eq!(
        actions
            .call(
                "send_message",
                json!({"case": "refuse_one", "review": {"title": "Check", "reasoning": []}})
            )
            .await
            .unwrap_err(),
        json!({"code": "no_body", "error": "Send text."})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "refuse_many"}))
            .await
            .unwrap_err(),
        json!({"code": "two_targets", "error": "Give thread or recipients.; Send text."})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "refuse_empty"}))
            .await
            .unwrap_err(),
        json!({"code": "problem", "error": ""})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "refuse_malformed_item"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "refuse_missing_problems"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );

    // 403 refusals.
    assert_eq!(
        actions
            .call("send_message", json!({"case": "forbid_door"}))
            .await
            .unwrap_err(),
        json!({"code": "no_person", "error": "Start HyperIdle first."})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "forbid_raw"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );

    // 400 validation errors vs unexpected 400.
    assert_eq!(
        actions
            .call("send_message", json!({"case": "bad_input_issues"}))
            .await
            .unwrap_err(),
        json!({"code": "INVALID_INPUT", "error": "review.title: Too small; Unrecognized key: \"extra\""})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "bad_input_malformed"}))
            .await
            .unwrap_err(),
        json!({"code": "INVALID_INPUT", "error": "Malformed JSON in request body"})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "bad_400_other"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );

    // 401, 503, and malformed 200 shapes.
    assert_eq!(
        actions
            .call(
                "send_message",
                json!({"case": "unauthorized", "review": {"title": "Check", "reasoning": []}})
            )
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "server_error"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "ok_missing_data"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "ok_null_data"}))
            .await
            .unwrap(),
        Value::Null
    );
    assert_eq!(
        actions
            .call("send_message", json!({"case": "ok_false_200"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );
    assert_eq!(
        actions
            .call("open_document", json!({"id": "doc-1"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );

    // Redirects are never followed.
    assert_eq!(
        actions
            .call("open_task", json!({"id": "t-1"}))
            .await
            .unwrap_err(),
        json!({"code": "unavailable", "error": "Workspace unavailable."})
    );
    assert_eq!(redirect_hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        local
            .query_one("SELECT count(*) FROM review_sessions", &[])
            .await
            .unwrap()
            .get::<_, i64>(0),
        0
    );

    server.abort();
}

async fn mcp_rpc(
    url: String,
    session_id: Option<String>,
    payload: Value,
) -> (Option<String>, Value) {
    tokio::task::spawn_blocking(move || {
        let agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(None)
            .build()
            .new_agent();
        let mut req = agent
            .post(&url)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json, text/event-stream");
        if let Some(id) = session_id {
            req = req.header("mcp-session-id", id);
        }
        let mut response = req.send(payload.to_string().as_str()).unwrap();
        let status = response.status().as_u16();
        assert!(
            status == 200 || status == 202,
            "unexpected MCP HTTP status {status}"
        );
        let sid = response
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let text = response.body_mut().read_to_string().unwrap();
        if text.trim().is_empty() {
            return (sid, Value::Null);
        }
        let body = if text.trim_start().starts_with('{') {
            serde_json::from_str(&text).unwrap()
        } else {
            // Streamable HTTP SSE frame: extract the last `data:` JSON line.
            let data = text
                .lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .last()
                .expect("SSE data line");
            serde_json::from_str(data).unwrap()
        };
        (sid, body)
    })
    .await
    .unwrap()
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn mcp_results_over_streamable_http() {
    let local = temp_local_db().await;
    local
        .batch_execute("INSERT INTO agent_runner_keys VALUES ('bot', 'secret', 0)")
        .await
        .unwrap();

    let api_router = Router::new()
        .route(
            "/api/actions/search_tasks",
            post(|| async {
                Json(json!({"ok": true, "data": [{"id": "t1", "title": "Ship"}]}))
            }),
        )
        .route(
            "/api/actions/send_message",
            post(|| async {
                (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Json(json!({"ok": false, "problems": [{"code": "no_body", "message": "Send text."}]})),
                )
            }),
        );
    let (api_addr, api_server) = spawn_router(api_router).await;
    let actions = Actions::new(local.clone(), api_addr, "bot", "s", Some("t1"), None).unwrap();

    let cancel = CancellationToken::new();
    let config =
        StreamableHttpServerConfig::default().with_cancellation_token(cancel.child_token());
    let svc = StreamableHttpService::<Actions, LocalSessionManager>::new(
        move || Ok(actions.clone()),
        Default::default(),
        config,
    );
    let (mcp_addr, mcp_server) = spawn_router(Router::new().route_service("/mcp", svc)).await;
    let mcp_url = format!("http://{mcp_addr}/mcp");

    let (sid, init) = mcp_rpc(
        mcp_url.clone(),
        None,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2025-03-26",
                "capabilities": {},
                "clientInfo": {"name": "test", "version": "1.0"}
            }
        }),
    )
    .await;
    let sid = sid.expect("mcp-session-id");
    assert_eq!(init["result"]["serverInfo"]["name"], "hyperidle");

    mcp_rpc(
        mcp_url.clone(),
        Some(sid.clone()),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    )
    .await;

    let (_, listed) = mcp_rpc(
        mcp_url.clone(),
        Some(sid.clone()),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
    )
    .await;
    let listed_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed_names, EXPECTED_CATALOG);

    // Array success payload must be returned as text content WITHOUT structuredContent.
    let (_, search_res) = mcp_rpc(
        mcp_url.clone(),
        Some(sid.clone()),
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {"name": "search_tasks", "arguments": {"ids": ["t1"]}}
        }),
    )
    .await;
    assert_eq!(search_res["result"]["isError"], json!(false));
    assert!(search_res["result"].get("structuredContent").is_none());
    let text = search_res["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(text).unwrap(),
        json!([{"id": "t1", "title": "Ship"}])
    );

    // Refusal error payload uses {code, error} text content with isError=true, no structuredContent.
    let (_, refuse_res) = mcp_rpc(
        mcp_url.clone(),
        Some(sid.clone()),
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {"name": "send_message", "arguments": {}}
        }),
    )
    .await;
    assert_eq!(refuse_res["result"]["isError"], json!(true));
    assert!(refuse_res["result"].get("structuredContent").is_none());
    let err_text = refuse_res["result"]["content"][0]["text"].as_str().unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(err_text).unwrap(),
        json!({"code": "no_body", "error": "Send text."})
    );

    // Unknown tool over MCP returns NOT_FOUND in {code, error}.
    let (_, unknown_res) = mcp_rpc(
        mcp_url.clone(),
        Some(sid.clone()),
        json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {"name": "bogus", "arguments": {}}
        }),
    )
    .await;
    assert_eq!(unknown_res["result"]["isError"], json!(true));
    assert!(unknown_res["result"].get("structuredContent").is_none());
    let unknown_text = unknown_res["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(unknown_text).unwrap(),
        json!({"code": "NOT_FOUND", "error": "Unknown tool: bogus"})
    );

    // Key revocation in DB takes effect on subsequent MCP tool calls.
    local
        .batch_execute("UPDATE agent_runner_keys SET moved_away = 1")
        .await
        .unwrap();
    let (_, revoked_res) = mcp_rpc(
        mcp_url.clone(),
        Some(sid),
        json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {"name": "search_tasks", "arguments": {}}
        }),
    )
    .await;
    assert_eq!(revoked_res["result"]["isError"], json!(true));
    let revoked_text = revoked_res["result"]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(revoked_text).unwrap(),
        json!({"code": "no_key", "error": "This agent has no key on this computer yet."})
    );

    cancel.cancel();
    mcp_server.abort();
    api_server.abort();
}
