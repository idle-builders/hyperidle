//! HTTP entry points shared by the local and remote Rust hosts.
mod actions;
mod adjust;
mod adjust_message;
mod changes;
mod cleanup;
pub mod clock;
mod concerned;
mod conversation_hits;
mod conversations;
pub mod cron;
mod directory;
mod document_edit;
mod document_input;
mod document_rows;
mod document_rules;
mod document_tree;
mod documents;
mod effects;
mod event_rules;
mod events;
mod excerpt;
mod find;
mod inbox_rows;
mod input;
mod live;
mod mentions;
mod plugin_edit;
mod plugin_files;
pub use plugin_files::PluginStorage;
mod plugin_input;
mod plugin_manifest;
mod plugin_parts;
mod plugins;
pub use plugins::BundledPlugins;
mod join;
mod login_token;
mod notices;
mod profile;
mod program_run;
mod reads;
mod receipts;
mod report;
mod request_rows;
mod requests;
mod review_fields;
mod send;
mod send_input;
mod send_rules;
mod send_target;
mod sessions;
mod signature;
mod start;
mod step_rules;
mod stop;
mod task_edit;
mod task_input;
mod task_rows;
mod task_rules;
mod task_search;
mod task_view;
mod thread_titles;
mod tokens;
mod user_edit;
mod user_input;
mod user_links;
mod user_rules;
mod user_teams;
mod visibility;
mod workflow_edit;
mod workflow_input;
mod workflows;
use axum::{
    Extension, Json, Router,
    extract::DefaultBodyLimit,
    extract::{OriginalUri, Request, State},
    http::{Method, StatusCode},
    middleware::{self, Next},
    response::IntoResponse,
    response::Response,
    routing::get,
};
use hyperidle_domain::sha::{Sha256, hex};
pub use live::Inbox;
use serde_json::{Value, json};
use std::time::SystemTime;
use std::{fmt, sync::Arc};

type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
struct SecretHash([u8; 32]);

/// The time taken must not tell how much of the key's hash matched: no early exit, and `black_box`
/// keeps the compiler from adding one.
fn same_hash(a: &[u8], b: &[u8]) -> bool {
    let differs = a
        .iter()
        .zip(b)
        .fold(0, |all, (x, y)| std::hint::black_box(all | (x ^ y)));
    a.len() == b.len() && differs == 0
}

#[cfg(test)]
mod same_hash_tests {
    use super::same_hash;

    #[test]
    fn only_the_same_bytes_are_the_same_hash() {
        let hash: [u8; 32] = std::array::from_fn(|i| i as u8);
        assert!(same_hash(&hash, &hash));
        for (at, bit) in [(0, 1), (0, 0x80), (15, 4), (31, 1), (31, 0x80)] {
            let mut other = hash;
            other[at] ^= bit;
            assert!(!same_hash(&hash, &other), "byte {at}");
        }
        // Differences that would cancel out if they were added up.
        let mut other = hash;
        (other[1], other[2]) = (hash[2], hash[1]);
        assert!(!same_hash(&hash, &other));
        assert!(!same_hash(&hash, &hash[..31]) && !same_hash(&hash[..0], &hash));
    }
}

impl fmt::Debug for SecretHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

#[derive(Clone)]
struct Workspace {
    issuer: Option<String>,
    inbox: Inbox,
    deployment: SecretHash,
    version: String,
    log: LogSink,
}

impl fmt::Debug for Workspace {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Workspace")
            .field("deployment", &self.deployment)
            .field("version", &self.version)
            .finish()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Credential {
    Deployment,
    User,
    Device,
}

impl Workspace {
    async fn holder(
        &self,
        hash: &str,
    ) -> Result<Option<(String, Credential)>, tokio_postgres::Error> {
        let db = self.inbox.db.read().await;
        let row = if let Some(issuer) = &self.issuer {
            db.query_opt(
                "SELECT u.id, false FROM users u JOIN device_sessions d ON d.key_hash=u.runner_device_hash
                 JOIN users owner ON owner.id=d.user_id AND owner.kind='human'
                  AND (owner.oidc_issuer,owner.oidc_subject)=(d.issuer,d.subject)
                 WHERE u.kind='ai' AND u.role<>'system' AND u.key_hash=$1 AND d.issuer=$2
                 UNION ALL
                 SELECT d.user_id, true FROM device_sessions d JOIN users u ON u.id=d.user_id
                 WHERE d.key_hash=$1 AND u.kind='human' AND d.issuer=$2
                 AND (u.oidc_issuer,u.oidc_subject)=(d.issuer,d.subject)",
                &[&hash,issuer],
            ).await?
        } else {
            db.query_opt("SELECT id, false FROM users WHERE key_hash=$1", &[&hash])
                .await?
        };
        row.map(|row| {
            Ok((
                row.try_get(0)?,
                if row.try_get::<_, bool>(1)? {
                    Credential::Device
                } else {
                    Credential::User
                },
            ))
        })
        .transpose()
    }

    fn log_rejected_auth(&self, method: &Method, path: &str, request: &Request) {
        (self.log)(&format_auth_log(
            &now(),
            "WARN",
            "rejected request: invalid or missing API key",
            json!({"method": method.as_str(), "path": path, "sourceIp": source_ip(
                request, std::env::var("HYPERIDLE_TRUST_PROXY").as_deref() == Ok("true")
            )}),
        ));
    }

    fn log_db_unavailable(&self, method: &Method, path: &str) {
        (self.log)(&format_auth_log(
            &now(),
            "ERROR",
            "workspace database unavailable",
            json!({"method":method.as_str(), "path":path}),
        ));
    }
}

#[derive(Clone)]
struct AuthenticatedUser(String, String);

pub fn shared_router(
    inbox: Inbox,
    deployment: &str,
    version: &str,
    issuer: &str,
    client: &str,
) -> Result<Router, &'static str> {
    router_with_log(
        inbox,
        deployment,
        version,
        Some(join::SignIn::new(issuer, client)?),
        Arc::new(|line| log::write(line.to_owned())),
    )
}
pub fn router(inbox: Inbox, deployment: &str, version: &str) -> Result<Router, &'static str> {
    router_with_log(
        inbox,
        deployment,
        version,
        None,
        Arc::new(|line| log::write(line.to_owned())),
    )
}

fn router_with_log(
    inbox: Inbox,
    deployment: &str,
    version: &str,
    sign_in: Option<join::SignIn>,
    log: LogSink,
) -> Result<Router, &'static str> {
    if deployment.trim().is_empty() {
        return Err("missing deployment key");
    }
    let version = if version.trim().is_empty() {
        "0.0.0".to_owned()
    } else {
        version.to_owned()
    };
    let ws = Workspace {
        issuer: sign_in.as_ref().map(|config| config.issuer.clone()),
        inbox,
        deployment: SecretHash(Sha256::digest(deployment)),
        version,
        log,
    };
    let (api, protected) = match sign_in {
        Some(s) => (join::routes(s), Router::new()),
        None => (
            Router::new(),
            Router::new().route("/start", axum::routing::post(start::create)),
        ),
    };
    let protected = protected
        .route(
            "/actions/search_plugins",
            axum::routing::post(actions::search_plugins),
        )
        .route(
            "/actions/edit_plugin",
            axum::routing::post(actions::edit_plugin),
        )
        .route("/search", axum::routing::get(find::get))
        .route(
            "/reads/read_message",
            axum::routing::post(actions::read_message),
        )
        .route(
            "/actions/open_thread",
            axum::routing::post(actions::open_thread),
        )
        .route(
            "/actions/search_threads",
            axum::routing::post(actions::search_threads),
        )
        .route("/health/auth", get(auth_health))
        .route(
            "/actions/send_message",
            axum::routing::post(actions::send_message),
        )
        .route(
            "/actions/adjust_thread",
            axum::routing::post(actions::adjust_thread),
        )
        .route("/auth/sign-out", axum::routing::post(join::sign_out))
        .route("/auth/ws-token", axum::routing::post(live::issue))
        .route(
            "/reads/list_requests",
            axum::routing::post(actions::list_requests),
        )
        .route(
            "/actions/edit_workflow",
            axum::routing::post(actions::edit_workflow),
        )
        .route(
            "/actions/search_workflows",
            axum::routing::post(actions::search_workflows),
        )
        .route(
            "/actions/search_sessions",
            axum::routing::post(actions::search_sessions),
        )
        .route(
            "/actions/stop_session",
            axum::routing::post(actions::stop_session),
        )
        .route(
            "/actions/edit_session",
            axum::routing::post(actions::edit_session),
        )
        .route(
            "/actions/search_users",
            axum::routing::post(actions::search_users),
        )
        .route(
            "/actions/open_user",
            axum::routing::post(actions::open_user),
        )
        .route(
            "/actions/search_tasks",
            axum::routing::post(actions::search_tasks),
        )
        .route("/runner/claim", axum::routing::post(actions::claim_agent))
        .route(
            "/actions/edit_user",
            axum::routing::post(actions::edit_user),
        )
        .route(
            "/actions/search_documents",
            axum::routing::post(actions::search_documents),
        )
        .route(
            "/actions/edit_document",
            axum::routing::post(actions::edit_document),
        )
        .route(
            "/actions/open_document",
            axum::routing::post(actions::open_document),
        )
        .route(
            "/actions/edit_task",
            axum::routing::post(actions::edit_task),
        )
        .route(
            "/actions/open_task",
            axum::routing::post(actions::open_task),
        )
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .layer(DefaultBodyLimit::disable())
        .layer(middleware::from_fn_with_state(ws.clone(), authenticate));
    let api_not_found = axum::routing::any(not_found)
        .layer(middleware::from_fn_with_state(ws.clone(), authenticate));
    let api = api
        .route(
            "/health",
            get(health).fallback_service(api_not_found.clone()),
        )
        .route("/ws", get(live::upgrade).fallback_service(api_not_found))
        .merge(protected)
        .method_not_allowed_fallback(not_found);
    let app = Router::new()
        .route("/health", get(root_health))
        .nest("/api", api)
        .fallback(outside_api)
        .method_not_allowed_fallback(outside_api)
        .with_state(ws);
    Ok(Router::new()
        .fallback_service(app)
        .layer(middleware::map_response(strip_allow)))
}

use hyperidle_domain::log::{self, timestamp};

fn now() -> String {
    timestamp(SystemTime::now())
}
fn source_ip(request: &Request, trust_proxy: bool) -> Option<&str> {
    if !trust_proxy {
        return None;
    }
    let first = request
        .headers()
        .get("x-forwarded-for")?
        .to_str()
        .ok()?
        .split(',')
        .next()?
        .trim();
    (!first.is_empty()).then_some(first)
}

fn format_auth_log(timestamp: &str, level: &str, message: &str, fields: Value) -> String {
    format!("{timestamp} {level} [server.auth] {message} {}", fields)
}

async fn root_health() -> Json<Value> {
    Json(json!({"status":"ok","timestamp":now(),"version":"0.0.0"}))
}

async fn health(State(ws): State<Workspace>) -> Json<Value> {
    Json(json!({"status":"ok","timestamp":now(),"version":ws.version}))
}

async fn strip_allow(mut response: Response) -> Response {
    if matches!(
        response.status(),
        StatusCode::UNAUTHORIZED | StatusCode::NOT_FOUND
    ) {
        response.headers_mut().remove(axum::http::header::ALLOW);
    }
    response
}

type Failure = (StatusCode, Json<Value>);

fn unauthorized() -> Failure {
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({"error":"Missing or invalid API key","code":"UNAUTHORIZED"})),
    )
}

/// The cause of an unexpected failure goes to the server's log, never to the
/// caller. A database error's DETAIL can hold stored values, so it stays out.
fn format_cause(error: &(dyn std::error::Error + 'static)) -> String {
    let mut line = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        line += &match cause.downcast_ref::<tokio_postgres::error::DbError>() {
            Some(db) => format!(": {} {}", db.code().code(), db.message()),
            None => format!(": {cause}"),
        };
        next = cause.source();
    }
    line
}

fn log_cause(error: &(dyn std::error::Error + 'static)) {
    log_unexpected(format_cause(error));
}

fn log_unexpected(cause: impl fmt::Display) {
    log::error("server", &format!("Unhandled error: {cause}"), Value::Null);
}

fn internal(error: impl std::error::Error + 'static) -> Failure {
    log_cause(&error);
    server_error()
}

fn unexpected(cause: impl fmt::Display) -> Failure {
    log_unexpected(cause);
    server_error()
}

fn server_error() -> Failure {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":"Internal server error","code":"INTERNAL_ERROR"})),
    )
}

async fn outside_api(uri: axum::http::Uri) -> Response {
    if uri.path().starts_with("/api") {
        return not_found().await.into_response();
    }
    (StatusCode::NOT_FOUND, "404 Not Found").into_response()
}

async fn not_found() -> Failure {
    (
        StatusCode::NOT_FOUND,
        Json(json!({"error":"Not found","code":"NOT_FOUND"})),
    )
}

async fn authenticate(
    State(ws): State<Workspace>,
    OriginalUri(uri): OriginalUri,
    mut request: Request,
    next: Next,
) -> Result<Response, Failure> {
    let method = request.method().clone();
    let path = uri.path();
    // Fetch joins repeated header fields before Hono looks up the key.
    let mut key = Sha256::new();
    let mut empty = true;
    for (index, part) in request.headers().get_all("x-api-key").iter().enumerate() {
        if index > 0 {
            key.update(b", ");
        }
        key.update(part.as_bytes());
        empty = index == 0 && part.is_empty();
    }
    if empty {
        ws.log_rejected_auth(&method, path, &request);
        return Err(unauthorized());
    }
    let digest = key.finish();
    let hash = hex(digest);
    let (user_id, credential) = match ws.holder(&hash).await.map_err(|error| {
        ws.log_db_unavailable(&method, path);
        internal(error)
    })? {
        Some(found) => found,
        None if same_hash(&digest, &ws.deployment.0) => (String::new(), Credential::Deployment),
        None => {
            ws.log_rejected_auth(&method, path, &request);
            return Err(unauthorized());
        }
    };
    request
        .extensions_mut()
        .insert(AuthenticatedUser(user_id, hash));
    request.extensions_mut().insert(credential);
    Ok(next.run(request).await)
}

async fn auth_health(
    Extension(AuthenticatedUser(user_id, _)): Extension<AuthenticatedUser>,
) -> Json<Value> {
    Json(json!({"status":"ok","timestamp":now(),"userId":user_id}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    #[test]
    fn secret_hash_debug_is_redacted() {
        let secret = "super-secret-deployment-key";
        let digest = Sha256::digest(secret);
        let hex_digest = hex(digest);
        let rendered = format!("{:?}", SecretHash(digest));
        assert_eq!(rendered, "[REDACTED]");
        assert!(!rendered.contains(secret));
        assert!(!rendered.contains(&hex_digest));
    }

    #[test]
    fn auth_log_line_has_metadata_and_escapes_path() {
        let request = axum::http::Request::builder()
            .header("x-forwarded-for", " 192.0.2.1 , 192.0.2.2")
            .body(axum::body::Body::empty())
            .unwrap();
        assert_eq!(source_ip(&request, false), None);
        let line = format_auth_log(
            "2026-12-23T15:00:00.000Z",
            "WARN",
            "rejected request: invalid or missing API key",
            json!({"method":"GET", "path":"/api/health/auth\nforged", "sourceIp":source_ip(&request,true)}),
        );
        assert!(line.contains("\"sourceIp\":\"192.0.2.1\""));
        assert!(line.contains("WARN [server.auth]"));
        assert!(line.contains("\"method\":\"GET\""));
        assert!(line.contains("\\nforged"));
        assert!(!line.contains('\n'));
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn rejected_and_unavailable_logs_never_contain_secrets() {
        let (db, connection) = tokio_postgres::connect(
            &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
            tokio_postgres::NoTls,
        )
        .await
        .unwrap();
        let driver = tokio::spawn(connection);
        db.batch_execute(
            "create temp table users(id text, kind text, key_hash text);
             insert into users values ('ada', 'human', encode(sha256('valid-human-secret'), 'hex')), ('bob','human',encode(sha256('one, two'),'hex'));",
        )
        .await
        .unwrap();

        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        let captured = logs.clone();
        let app = router_with_log(
            Inbox::new(Arc::new(tokio::sync::RwLock::new(db))),
            "deployment-top-secret",
            "1.2.3",
            None,
            Arc::new(move |line| captured.lock().unwrap().push(line.to_owned())),
        )
        .unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        async fn hit(addr: std::net::SocketAddr, path: &str, key: Option<&str>) -> u16 {
            let mut client = TcpStream::connect(addr).await.unwrap();
            let header = key
                .map(|k| format!("X-API-Key: {k}\r\n"))
                .unwrap_or_default();
            let req = format!(
                "GET {path} HTTP/1.1\r\nHost: localhost\r\n{header}Connection: close\r\n\r\n"
            );
            client.write_all(req.as_bytes()).await.unwrap();
            let mut res = String::new();
            client.read_to_string(&mut res).await.unwrap();
            res.split_whitespace().nth(1).unwrap().parse().unwrap()
        }

        // Valid request emits no auth log line.
        assert_eq!(
            hit(addr, "/api/health/auth", Some("valid-human-secret")).await,
            200
        );
        assert_eq!(
            hit(addr, "/api/health/auth", Some("one\r\nX-API-Key: two")).await,
            200
        );
        assert!(logs.lock().unwrap().is_empty());

        // Missing key and wrong key (with query-string secret) emit WARN without leaking secrets.
        assert_eq!(
            hit(addr, "/api/health/auth?token=query-secret", None).await,
            401
        );
        assert_eq!(
            hit(
                addr,
                "/api/health/auth?token=query-secret",
                Some("wrong-caller-secret")
            )
            .await,
            401
        );

        // DB loss emits ERROR without leaking secrets or Postgres error text.
        driver.abort();
        let _ = driver.await;
        assert_eq!(
            hit(addr, "/api/health/auth", Some("deployment-top-secret")).await,
            500
        );

        let lines = logs.lock().unwrap().clone();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("WARN [server.auth]"));
        assert!(lines[0].contains("\"/api/health/auth\""));
        assert!(lines[0].contains("\"sourceIp\":null"));
        assert!(lines[1].contains("WARN [server.auth]"));
        assert!(lines[1].contains("\"/api/health/auth\""));
        assert!(lines[2].contains("ERROR [server.auth]"));
        for line in &lines {
            assert!(!line.contains("valid-human-secret"));
            assert!(!line.contains("wrong-caller-secret"));
            assert!(!line.contains("deployment-top-secret"));
            assert!(!line.contains("query-secret"));
        }

        server.abort();
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn format_cause_includes_sqlstate_and_omits_detail() {
        let (db, connection) = tokio_postgres::connect(
            &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
            tokio_postgres::NoTls,
        )
        .await
        .unwrap();
        let driver = tokio::spawn(connection);
        db.batch_execute(
            "create temp table secrets(id text primary key);
             insert into secrets values ('super-secret-value-123');",
        )
        .await
        .unwrap();
        let err = db
            .execute("insert into secrets values ('super-secret-value-123')", &[])
            .await
            .unwrap_err();
        let raw_detail = err.as_db_error().and_then(|d| d.detail()).unwrap_or("");
        assert!(
            raw_detail.contains("super-secret-value-123"),
            "test setup must produce a Postgres DETAIL containing the stored value: {err:?}"
        );
        let formatted = format_cause(&err);
        assert!(formatted.contains("23505"), "{formatted}");
        assert!(formatted.contains("duplicate key value"), "{formatted}");
        assert!(
            !formatted.contains("super-secret-value-123"),
            "DETAIL must stay out of server logs: {formatted}"
        );
        driver.abort();
    }
}
