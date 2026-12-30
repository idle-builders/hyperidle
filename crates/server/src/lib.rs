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
mod user_edit;
mod user_input;
mod user_links;
mod user_rules;
mod user_teams;
mod visibility;
mod workflow_edit;
mod workflow_input;
mod workflows;
use hyperidle_domain::sha::{Sha256, hex};
use hyperidle_http::{BodyError, Headers, Limits, Places, Request, Response, address_bucket};
pub use live::Inbox;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, SystemTime};
use std::{fmt, future::Future, hash::BuildHasher, net::IpAddr, sync::Arc};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

// What a server on the open internet holds at most. No person, and no runner with many agents,
// comes near any of these.
/// Open connections in all; each costs a few kilobytes.
const CONNECTIONS: usize = 8192;
/// From one address: an office shares one, and 100 people with several windows stay well below.
const PER_ADDRESS: usize = if cfg!(test) { 4 } else { 2048 };
/// A connection with no request is closed. Longer than our clients keep one, which is 90 seconds.
const IDLE: Duration = Duration::from_millis(if cfg!(test) { 500 } else { 120_000 });
/// A body after sign-in. The app reads no answer above 8 MiB, so no document comes near.
const MAX_BODY: usize = 32 << 20;

#[derive(Clone)]
struct SecretHash([u8; 32]);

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
    bundles: Option<BundledPlugins>,
    storage: Option<PluginStorage>,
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

/// Key lookups of one sender under way at once; more wait. A stranger who floods us with
/// wrong keys queues behind themselves, not before everybody else.
struct Lanes {
    lanes: [Semaphore; 256],
    /// Seeded at random: nobody can choose whom they share a lane with.
    seed: std::hash::RandomState,
}

impl Lanes {
    const EACH: usize = 4;

    fn new() -> Self {
        Self {
            lanes: std::array::from_fn(|_| Semaphore::new(Self::EACH)),
            seed: Default::default(),
        }
    }

    fn of(&self, sender: Option<IpAddr>) -> &Semaphore {
        &self.lanes[self.seed.hash_one(sender) as usize % self.lanes.len()]
    }
}

impl Workspace {
    async fn holder(
        &self,
        hash: &str,
    ) -> Result<Option<(String, Credential)>, tokio_postgres::Error> {
        // Whatever is sent at once is answered in turn: hundreds of these would hold up every write.
        let _turn = self.inbox.lookups.acquire().await;
        self.holder_on(&*self.inbox.db.read().await, hash).await
    }

    // A key can change while both readers are busy. Check it in the snapshot it opens.
    async fn snapshot<'a>(
        &self,
        db: &'a mut tokio_postgres::Client,
        actor: &str,
        hash: &str,
    ) -> Result<tokio_postgres::Transaction<'a>, Failure> {
        let tx = db
            .build_transaction()
            .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
            .read_only(true)
            .start()
            .await
            .map_err(internal)?;
        if !actor.is_empty()
            && self
                .holder_on(tx.client(), hash)
                .await
                .map_err(internal)?
                .is_none_or(|(id, _)| id != actor)
        {
            return Err(unauthorized());
        }
        Ok(tx)
    }

    async fn holder_on(
        &self,
        db: &tokio_postgres::Client,
        hash: &str,
    ) -> Result<Option<(String, Credential)>, tokio_postgres::Error> {
        Ok(self.holders_on(db, &[hash]).await?.remove(hash))
    }

    /// Whose each of the keys is, those that are somebody's.
    async fn holders_on(
        &self,
        db: &tokio_postgres::Client,
        hashes: &[&str],
    ) -> Result<HashMap<String, (String, Credential)>, tokio_postgres::Error> {
        let rows = if let Some(issuer) = &self.issuer {
            db.query(
                "SELECT key_hash,min(id),bool_or(device) FROM (
                 SELECT u.key_hash, u.id, false AS device FROM users u JOIN device_sessions d ON d.key_hash=u.runner_device_hash
                 JOIN users owner ON owner.id=d.user_id AND owner.kind='human'
                  AND (owner.oidc_issuer,owner.oidc_subject)=(d.issuer,d.subject)
                 WHERE u.kind='ai' AND u.role<>'system' AND u.key_hash=ANY($1) AND d.issuer=$2
                 UNION ALL
                 SELECT d.key_hash, d.user_id, true FROM device_sessions d JOIN users u ON u.id=d.user_id
                 WHERE d.key_hash=ANY($1) AND u.kind='human' AND d.issuer=$2
                 AND (u.oidc_issuer,u.oidc_subject)=(d.issuer,d.subject)
                 ) holders GROUP BY key_hash HAVING count(*)=1",
                &[&hashes, issuer],
            ).await?
        } else {
            db.query(
                "SELECT key_hash, min(id), false FROM users WHERE key_hash=ANY($1)
                 GROUP BY key_hash HAVING count(*)=1",
                &[&hashes],
            )
            .await?
        };
        rows.iter()
            .map(|row| {
                let credential = if row.try_get::<_, bool>(2)? {
                    Credential::Device
                } else {
                    Credential::User
                };
                Ok((row.try_get(0)?, (row.try_get(1)?, credential)))
            })
            .collect()
    }

    fn log_db_unavailable(&self, method: &str, path: &str) {
        (self.log)(&format_auth_log(
            &now(),
            "ERROR",
            "workspace database unavailable",
            json!({"method":method, "path":log_path(path)}),
        ));
    }
}

/// Who sent a request.
struct Person {
    /// Empty for the deployment key, which is nobody's.
    id: String,
    hash: String,
    credential: Credential,
}

/// What an action was sent.
struct Sent<'a> {
    headers: &'a Headers,
    body: Result<Vec<u8>, BodyError>,
}

async fn sent(request: &mut Request) -> Sent<'_> {
    let body = request.body(MAX_BODY).await;
    Sent {
        headers: &request.head.headers,
        body,
    }
}

/// A field's value, if it is visible ASCII.
fn visible(value: &[u8]) -> Option<&str> {
    value
        .iter()
        .all(|&b| b == b'\t' || (0x20..0x7f).contains(&b))
        .then(|| str::from_utf8(value).ok())
        .flatten()
}

/// The server of one workspace, ready to answer.
#[derive(Clone)]
pub struct App {
    ws: Workspace,
    sign_in: Option<join::SignIn>,
    trust_proxy: bool,
    /// It listens on this computer only and nobody signs in: a person's own Mac.
    local_only: bool,
    connections: usize,
    /// Requests under way and live connections of each sender a trusted proxy names.
    forwarded: Arc<Places<Option<IpAddr>>>,
    lanes: Arc<Lanes>,
}

impl fmt::Debug for App {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.ws.fmt(f)
    }
}

pub fn shared_router(
    inbox: Inbox,
    deployment: &str,
    version: &str,
    issuer: &str,
    client: &str,
) -> Result<App, &'static str> {
    router_with_log(
        inbox,
        deployment,
        version,
        Some(join::SignIn::new(issuer, client)?),
        Arc::new(|line| log::write(line.to_owned())),
    )
}
pub fn router(inbox: Inbox, deployment: &str, version: &str) -> Result<App, &'static str> {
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
) -> Result<App, &'static str> {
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
        bundles: None,
        storage: None,
    };
    Ok(App {
        ws,
        sign_in,
        trust_proxy: std::env::var("HYPERIDLE_TRUST_PROXY").as_deref() == Ok("true"),
        local_only: false,
        connections: CONNECTIONS,
        forwarded: Arc::new(Places::new(usize::MAX, PER_ADDRESS)),
        lanes: Arc::new(Lanes::new()),
    })
}

/// Serves `listener` with `app` until this future is dropped.
pub async fn serve(listener: TcpListener, app: App) {
    serve_until(listener, app, std::future::pending()).await;
}

/// Serves `listener` until `stop` ends: requests under way are then finished and live
/// connections closed.
pub async fn serve_until(listener: TcpListener, mut app: App, stop: impl Future<Output = ()>) {
    app.local_only = app.sign_in.is_none()
        && !app.trust_proxy
        && listener.local_addr().is_ok_and(|a| a.ip().is_loopback());
    // Where few files may be open, one address does not get all the places either.
    let per_address = PER_ADDRESS.min((app.connections / 4).max(1));
    app.forwarded = Arc::new(Places::new(usize::MAX, per_address));
    let limits = Limits {
        connections: app.connections,
        // Behind a proxy every connection is the proxy's: senders are counted where it names them.
        per_address: if app.trust_proxy {
            app.connections
        } else {
            per_address
        },
        idle: Some(IDLE),
    };
    let app = Arc::new(app);
    hyperidle_http::serve_limited(listener, limits, stop, move |request| {
        let app = app.clone();
        Box::pin(async move { app.answer(request).await })
    })
    .await;
}

/// The names a browser gives this computer, with any port.
fn is_this_computer(host: &[u8]) -> bool {
    let Some(host) = visible(host) else {
        return false;
    };
    let (name, port) = match host.rfind(':') {
        Some(at) if !host[at..].contains(']') => host.split_at(at),
        _ => (host, ""),
    };
    port.bytes().skip(1).all(|b| b.is_ascii_digit())
        && (name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "[::1]")
}

fn json_response(status: u16, value: &Value) -> Response {
    Response::new(status).body("application/json", value.to_string())
}

fn answered(answer: Result<Value, Failure>) -> Response {
    match answer {
        Ok(value) => json_response(200, &value),
        Err((status, value)) => json_response(status, &value),
    }
}

impl App {
    /// A Mac service can inherit just 256 open files. Leave room for the database,
    /// plugin files and logs even when the hard limit is low.
    pub fn reserve_files(mut self) -> Self {
        const RESERVE: usize = 64;
        let mut limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        // Both calls borrow this structure only for the call.
        if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0 {
            let current = limit.rlim_cur;
            limit.rlim_cur = limit.rlim_max.min((CONNECTIONS + RESERVE) as libc::rlim_t);
            if current < limit.rlim_cur
                && unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) } != 0
            {
                limit.rlim_cur = current;
            }
            self.connections = (limit.rlim_cur as usize).saturating_sub(RESERVE).max(1);
        }
        self
    }

    /// Where the plugins that ship with the server are.
    pub fn bundled(mut self, plugins: BundledPlugins) -> Self {
        self.ws.bundles = Some(plugins);
        self
    }

    /// Where installed plugins keep their files.
    pub fn storage(mut self, storage: PluginStorage) -> Self {
        self.ws.storage = Some(storage);
        self
    }

    /// The whole table of routes. A `HEAD` is answered as its `GET`, without the body.
    pub async fn answer(&self, request: &mut Request) -> Response {
        let head = &request.head;
        // A page of another site whose name was pointed at this computer names that site here.
        if self.local_only && !head.headers.get("host").is_none_or(is_this_computer) {
            return answered(Err(forbidden()));
        }
        let sender = if self.trust_proxy {
            match self.forwarded.take(self.sender(request)) {
                None => return Response::new(503),
                place => place,
            }
        } else {
            None
        };
        let method = match head.method.as_str() {
            "HEAD" => "GET",
            method => method,
        }
        .to_owned();
        let method = method.as_str();
        let path = head.path().to_owned();
        let api = path
            .strip_prefix("/api")
            .filter(|rest| rest.is_empty() || (rest.starts_with('/') && *rest != "/"));
        let Some(route) = api else {
            return match (method, path.as_str()) {
                ("GET", "/health") => answered(Ok(health("0.0.0"))),
                (_, path) if path.starts_with("/api") => answered(Err(not_found())),
                _ => Response::text(404, "404 Not Found"),
            };
        };
        // What nobody has to sign in for.
        let ws = &self.ws;
        match (method, route, &self.sign_in) {
            ("GET", "/health", _) => return answered(Ok(health(&ws.version))),
            ("GET", "/join", Some(config)) => return answered(join::discover(config).await),
            ("POST", "/join", Some(config)) => {
                return answered(join::join(ws, config, request).await);
            }
            ("POST", "/auth/backchannel-logout", Some(config)) => {
                let response = match join::provider_logout(ws, config, request).await {
                    Ok(()) => Response::new(200),
                    Err(failure) => answered(Err(failure)),
                };
                return response.with("cache-control", "no-store");
            }
            (_, "/join" | "/auth/backchannel-logout", Some(_)) => {
                return answered(Err(not_found()));
            }
            _ => {}
        }
        let who = match self.sign_in_of(request).await {
            Ok(who) => who,
            Err(failure) => return answered(Err(failure)),
        };
        answered(match (method, route) {
            ("GET", "/health/auth") => Ok(auth_health(&who.id)),
            ("GET", "/search") => {
                match find::get(ws, who, request.head.query(), request.disconnected()).await {
                    Ok(Some(found)) => Ok(found),
                    Ok(None) => return Response::new(408),
                    Err(failure) => Err(failure),
                }
            }
            ("POST", "/start") if self.sign_in.is_none() => {
                start::create(ws, who, sent(request).await).await
            }
            ("POST", "/auth/sign-out") => join::sign_out(ws, who).await,
            ("GET", "/ws") => return live::upgrade(ws, request, who, sender),
            ("POST", "/runner/claim") => actions::claim_agent(ws, who, sent(request).await).await,
            ("POST", "/reads/read_message") => {
                actions::read_message(ws, who, sent(request).await).await
            }
            ("POST", "/reads/list_requests") => {
                actions::list_requests(ws, who, sent(request).await).await
            }
            ("POST", "/actions/open_user") => {
                actions::open_user(ws, who, sent(request).await).await
            }
            ("POST", "/actions/edit_user") => {
                actions::edit_user(ws, who, sent(request).await).await
            }
            ("POST", "/actions/search_users") => {
                actions::search_users(ws, who, sent(request).await).await
            }
            ("POST", "/actions/open_task") => {
                actions::open_task(ws, who, sent(request).await).await
            }
            ("POST", "/actions/edit_task") => {
                actions::edit_task(ws, who, sent(request).await).await
            }
            ("POST", "/actions/search_tasks") => {
                actions::search_tasks(ws, who, sent(request).await).await
            }
            ("POST", "/actions/open_thread") => {
                actions::open_thread(ws, who, sent(request).await).await
            }
            ("POST", "/actions/adjust_thread") => {
                actions::adjust_thread(ws, who, sent(request).await).await
            }
            ("POST", "/actions/search_threads") => {
                actions::search_threads(ws, who, sent(request).await).await
            }
            ("POST", "/actions/send_message") => {
                actions::send_message(ws, who, sent(request).await).await
            }
            ("POST", "/actions/open_document") => {
                actions::open_document(ws, who, sent(request).await).await
            }
            ("POST", "/actions/edit_document") => {
                actions::edit_document(ws, who, sent(request).await).await
            }
            ("POST", "/actions/search_documents") => {
                actions::search_documents(ws, who, sent(request).await).await
            }
            ("POST", "/actions/edit_workflow") => {
                actions::edit_workflow(ws, who, sent(request).await).await
            }
            ("POST", "/actions/search_workflows") => {
                actions::search_workflows(ws, who, sent(request).await).await
            }
            ("POST", "/actions/search_sessions") => {
                actions::search_sessions(ws, who, sent(request).await).await
            }
            ("POST", "/actions/edit_session") => {
                actions::edit_session(ws, who, sent(request).await).await
            }
            ("POST", "/actions/stop_session") => {
                actions::stop_session(ws, who, sent(request).await).await
            }
            ("POST", "/actions/edit_plugin") => {
                actions::edit_plugin(ws, who, sent(request).await).await
            }
            ("POST", "/actions/search_plugins") => {
                actions::search_plugins(ws, who, sent(request).await).await
            }
            _ => Err(not_found()),
        })
    }

    /// Who is counted as one: an address, or the network of an IPv6 one. `None` for all whom a
    /// proxy does not name.
    fn sender(&self, request: &Request) -> Option<IpAddr> {
        let address = if self.trust_proxy {
            source_ip(&request.head.headers, true)?
        } else {
            request.peer
        };
        Some(address_bucket(address))
    }

    async fn sign_in_of(&self, request: &Request) -> Result<Person, Failure> {
        let (ws, head) = (&self.ws, &request.head);
        let (method, path) = (head.method.as_str(), head.path());
        let rejected = || {
            (ws.log)(&format_auth_log(
                &now(),
                "WARN",
                "rejected request: invalid or missing API key",
                json!({"method": method, "path": log_path(path), "sourceIp": source_ip(&head.headers, self.trust_proxy)}),
            ));
            unauthorized()
        };
        // Fetch joins repeated header fields before Hono looks up the key.
        let mut key = Sha256::new();
        let mut empty = true;
        for (index, part) in head.headers.all("x-api-key").enumerate() {
            if index > 0 {
                key.update(b", ");
            }
            key.update(part);
            empty = index == 0 && part.is_empty();
        }
        if empty {
            return Err(rejected());
        }
        let digest = key.finish();
        let hash = hex(digest);
        let _lane = self.lanes.of(self.sender(request)).acquire().await;
        let (id, credential) = match ws.holder(&hash).await.map_err(|error| {
            ws.log_db_unavailable(method, path);
            internal(error)
        })? {
            Some(found) => found,
            None if hyperidle_domain::same_bytes(&digest, &ws.deployment.0) => {
                (String::new(), Credential::Deployment)
            }
            None => return Err(rejected()),
        };
        Ok(Person {
            id,
            hash,
            credential,
        })
    }
}

use hyperidle_domain::log::{self, timestamp};

fn now() -> String {
    timestamp(SystemTime::now())
}
/// The sender as a trusted proxy names it: the last address, which the proxy itself wrote.
/// Whatever stands before it came from the sender, in any bytes.
fn source_ip(headers: &Headers, trust_proxy: bool) -> Option<IpAddr> {
    if !trust_proxy {
        return None;
    }
    let last = headers
        .all("x-forwarded-for")
        .flat_map(|value| value.split(|&b| b == b','))
        .map(<[u8]>::trim_ascii)
        .rfind(|item| !item.is_empty())?;
    let last = str::from_utf8(last).ok()?;
    // Some proxies add the port.
    let with_port = || last.parse::<std::net::SocketAddr>().map(|a| a.ip());
    last.parse().or_else(|_| with_port()).ok()
}

/// Enough of a path for the log, which a stranger must not fill.
fn log_path(path: &str) -> &str {
    &path[..path.floor_char_boundary(256)]
}

fn format_auth_log(timestamp: &str, level: &str, message: &str, fields: Value) -> String {
    format!("{timestamp} {level} [server.auth] {message} {}", fields)
}

fn health(version: &str) -> Value {
    json!({"status":"ok","timestamp":now(),"version":version})
}

type Failure = (u16, Value);

fn unauthorized() -> Failure {
    (
        401,
        json!({"error":"Missing or invalid API key","code":"UNAUTHORIZED"}),
    )
}

fn forbidden() -> Failure {
    (403, json!({"error":"Forbidden","code":"FORBIDDEN"}))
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

fn refused(problems: Vec<Value>) -> Failure {
    (422, json!({"ok":false,"problems":problems}))
}

fn server_error() -> Failure {
    (
        500,
        json!({"error":"Internal server error","code":"INTERNAL_ERROR"}),
    )
}

fn not_found() -> Failure {
    (404, json!({"error":"Not found","code":"NOT_FOUND"}))
}

fn auth_health(user_id: &str) -> Value {
    json!({"status":"ok","timestamp":now(),"userId":user_id})
}

#[cfg(test)]
mod limit_tests;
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
        let (head, _) = hyperidle_http::request_head(
            b"GET / HTTP/1.1\r\nHost: a\r\nX-Forwarded-For: 203.0.113.9\r\nX-Forwarded-For: 192.0.2.2 , 192.0.2.1\r\n\r\n",
        )
        .unwrap()
        .unwrap();
        assert_eq!(source_ip(&head.headers, false), None);
        let line = format_auth_log(
            "2026-12-23T15:00:00.000Z",
            "WARN",
            "rejected request: invalid or missing API key",
            json!({"method":"GET", "path":"/api/health/auth\nforged", "sourceIp":source_ip(&head.headers,true)}),
        );
        assert!(line.contains("\"sourceIp\":\"192.0.2.1\""));
        assert!(line.contains("WARN [server.auth]"));
        assert!(line.contains("\"method\":\"GET\""));
        assert!(line.contains("\\nforged"));
        assert!(!line.contains('\n'));
    }

    #[test]
    fn the_sender_is_the_last_address_whatever_stands_before_it() {
        for (sent, expected) in [
            (&b"X-Forwarded-For: \x80, 192.0.2.9"[..], Some("192.0.2.9")),
            (
                b"X-Forwarded-For: 192.0.2.9\r\nX-Forwarded-For: ",
                Some("192.0.2.9"),
            ),
            (
                b"X-Forwarded-For: 192.0.2.1\r\nX-Forwarded-For: 192.0.2.9:4711",
                Some("192.0.2.9"),
            ),
            (b"X-Forwarded-For: 192.0.2.9, \x80", None),
            (b"Accept: *", None),
        ] {
            let raw = [b"GET / HTTP/1.1\r\nHost: a\r\n", sent, b"\r\n\r\n"].concat();
            let (head, _) = hyperidle_http::request_head(&raw).unwrap().unwrap();
            let expected = expected.map(|address| address.parse().unwrap());
            assert_eq!(source_ip(&head.headers, true), expected);
        }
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
        let server = tokio::spawn(serve(listener, app));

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
