mod read_input;
use super::*;
use crate::changes::{Effects, Said};
use crate::input::Rule::{
    Array, Boolean, Datetime, Enum, Integer, Nonempty, Nullable, Object, Positive, String as Text,
    Uuid,
};
use crate::input::{Field, Rule, check};
use crate::receipts::{self, Receipt};
use crate::workflows::Search;
use hyperidle_http::{BodyError, Headers};
use hyperidle_pg::Transaction;

fn validation(issues: Vec<Value>) -> Failure {
    (
        400,
        json!({"error":"Validation failed","code":"VALIDATION_ERROR","details":{"issues":issues}}),
    )
}
/// The media types the old server read a body from.
fn is_json_content_type(headers: &Headers) -> bool {
    let Some(raw) = headers.get("content-type").and_then(crate::visible) else {
        return false;
    };
    let raw = raw.to_ascii_lowercase();
    let Some(rest) = raw.strip_prefix("application/") else {
        return false;
    };
    let mut parts = rest.split(';');
    let sub = parts.next().unwrap_or("");
    let json = sub == "json"
        || sub.strip_suffix("+json").is_some_and(|vendor| {
            !vendor.is_empty()
                && vendor
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b"-.".contains(&b))
        });
    json && parts.all(|parameter| {
        parameter
            .trim_start()
            .split_once('=')
            .is_some_and(|(name, value)| {
                !name.is_empty()
                    && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    && !value.is_empty()
            })
    })
}

pub(super) async fn list_requests(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    if actor.is_empty() {
        return Err(no_person());
    }
    let input = action_body(headers, body)?;
    check(REQUEST_SEARCH, &input).map_err(validation)?;
    let result = crate::requests::list(
        &ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
            .await?,
        &actor,
        &input,
    )
    .await;
    let data = result.map_err(crate::internal)?;
    Ok(json!({"ok":true,"data":data}))
}

const REQUEST_SEARCH: Rule = Object(
    &[
        Field(
            "limit",
            Integer {
                min: 1,
                max: Some(50),
            },
            false,
        ),
        Field(
            "before",
            Object(
                &[
                    Field("createdAt", Datetime, true),
                    Field("messageId", Nonempty, true),
                ],
                true,
            ),
            false,
        ),
    ],
    true,
);

fn checked(rule: Rule, input: Value) -> Result<Value, Failure> {
    check(rule, &input).map_err(validation)?;
    Ok(input)
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

const WORKFLOW_SEARCH: Rule = Object(
    &[
        Field("ids", Array(&Text, false), false),
        Field("teamIds", Array(&Text, false), false),
        Field("agentId", Text, false),
    ],
    true,
);

fn parse_search(input: Value) -> Result<Search, Failure> {
    let input = checked(WORKFLOW_SEARCH, input)?;
    let list = |field: &str| {
        let items = input[field].as_array()?;
        Some(items.iter().filter_map(text).collect())
    };
    Ok(Search {
        ids: list("ids"),
        team_ids: list("teamIds"),
        agent_id: text(&input["agentId"]),
    })
}

pub(super) async fn search_workflows(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let search = action_input(headers, body, &actor, parse_search)?;
    let rows = crate::workflows::search(
        ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
            .await?
            .client(),
        &actor,
        search,
    )
    .await
    .map_err(crate::internal)?;
    Ok(json!({"ok":true,"data":rows}))
}

pub(super) async fn read_message(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<String, Failure> {
    use crate::reads::ResultBody::*;
    if actor.is_empty() {
        return Err(no_person());
    }
    let input = action_body(headers, body)?;
    read_input::parse(&input)?;
    let result = crate::reads::read(
        &ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
            .await?,
        &actor,
        &input,
    )
    .await;
    let fail = |code: &str, message: &str| {
        (
            422,
            json!({"ok":false,"problems":[{"code":code,"message":message}]}),
        )
    };
    let data = match result.map_err(crate::internal)? {
        Missing => return Err(fail("not_found", "Not found")),
        Found(data) => data,
    };
    let body = json!({"ok":true,"data":data}).to_string();
    if body.len() > 8 * 1024 * 1024 {
        return Err(fail(
            "message_too_large",
            "Message exceeds the read size limit.",
        ));
    }
    Ok(body)
}

fn no_person() -> Failure {
    (
        403,
        json!({"ok":false,"problems":[{"code":"no_person","message":"This key belongs to no one yet. Start HyperIdle or join a team first."}]}),
    )
}

fn action_input<T>(
    headers: &Headers,
    body: Result<Vec<u8>, BodyError>,
    actor: &str,
    parse: impl FnOnce(Value) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let value = action_body(headers, body)?;
    let search = parse(value)?;
    if actor.is_empty() {
        return Err(no_person());
    }
    Ok(search)
}
const SESSION_SEARCH: Rule = Object(
    &[
        Field("taskId", Text, false),
        Field("threadId", Text, false),
        Field("agentId", Text, false),
        Field("state", Enum(&["queued", "running", "ended"]), false),
        Field("withHandoverNotes", Boolean, false),
        Field(
            "limit",
            Integer {
                min: 1,
                max: Some(100),
            },
            false,
        ),
    ],
    true,
);

fn session_input(input: Value) -> Result<crate::sessions::Search, Failure> {
    let input = checked(SESSION_SEARCH, input)?;
    Ok(crate::sessions::Search {
        task_id: text(&input["taskId"]),
        thread_id: text(&input["threadId"]),
        agent_id: text(&input["agentId"]),
        state: text(&input["state"]),
        with_handover_notes: input["withHandoverNotes"] == true,
        limit: input["limit"].as_f64().map_or(50, |n| n as usize),
    })
}

pub(super) async fn search_sessions(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let search = action_input(headers, body, &actor, session_input)?;
    let mut db = ws.inbox.reader().await;
    let tx = ws.snapshot(&mut db, &actor, &hash).await?;
    let rows = crate::sessions::search(tx.client(), &actor, search)
        .await
        .map_err(crate::internal)?;
    Ok(json!({"ok":true,"data":rows}))
}
fn id_input(input: Value) -> Result<String, Failure> {
    let input = checked(Object(&[Field("id", Text, true)], true), input)?;
    Ok(text(&input["id"]).unwrap_or_default())
}

pub(super) async fn stop_session(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    use crate::stop::Outcome::*;
    let id = action_input(headers, body, &actor, id_input)?;
    let problem = |code: &str, message: &str| {
        (
            422,
            json!({"ok":false,"problems":[{"code":code,"message":message}]}),
        )
    };
    match crate::stop::request(&*ws.inbox.db.read().await, &actor, &id, &now())
        .await
        .map_err(crate::internal)?
    {
        Accepted => {}
        MissingSession => return Err(problem("not_found", "Session not found.")),
        MissingAgent => return Err(problem("not_found", "Agent not found.")),
        Forbidden => {
            return Err(problem(
                "forbidden",
                "Only the agent's owner or a team member may stop it.",
            ));
        }
    }
    Ok(json!({"ok":true,"data":null}))
}

const REPORT: Rule = Object(
    &[
        Field("id", Text, true),
        Field("reportId", Uuid, false),
        Field("taskId", Nullable(&Text), false),
        Field("threadId", Nullable(&Text), false),
        Field("state", Enum(&["queued", "running", "ended"]), true),
        Field(
            "outcome",
            Nullable(&Enum(&["completed", "failed", "stopped", "paused"])),
            false,
        ),
        Field("attempt", Integer { min: 1, max: None }, false),
        Field("failureReason", Nullable(&Text), false),
        Field("handoverNotes", Nullable(&Text), false),
        Field("tokensJson", Nullable(&Text), false),
    ],
    true,
);

pub(super) async fn edit_session(
    ws: &Workspace,
    Person {
        id: actor,
        hash,
        credential,
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let input = action_input(headers, body, &actor, |v| checked(REPORT, v))?;
    // The body may have arrived after ownership changed. Lock the credential
    // through commit so a late start cannot outlive the old runner.
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let check = match credential {
        Credential::Device => {
            "SELECT FROM device_sessions WHERE user_id=$1 AND key_hash=$2 FOR SHARE"
        }
        Credential::User => "SELECT FROM users WHERE id=$1 AND key_hash=$2 FOR SHARE",
        Credential::Deployment => return Err(unauthorized()),
    };
    if tx
        .query_opt(check, &[&actor, &hash])
        .await
        .map_err(crate::internal)?
        .is_none()
    {
        tx.rollback().await.map_err(crate::internal)?;
        return Err(unauthorized());
    }
    let Some(session) = crate::report::record(tx, &actor, &input, &now())
        .await
        .map_err(crate::internal)?
    else {
        return Err((
            422,
            json!({"ok":false,"problems":[{"code":"forbidden","message":"You may only manage your own sessions."}]}),
        ));
    };
    drop(db);
    Ok(json!({"ok":true,"data":session}))
}

fn action_body(headers: &Headers, body: Result<Vec<u8>, BodyError>) -> Result<Value, Failure> {
    if !is_json_content_type(&headers) {
        return Ok(json!({}));
    }
    // Malformed JSON was an unexpected failure to the old server.
    let bytes = body.map_err(|error| crate::unexpected(format_args!("{error:?}")))?;
    serde_json::from_slice(&bytes).map_err(crate::internal)
}

const PROFILE: Rule = Object(
    &[
        Field("id", Nonempty, false),
        Field("unread", Boolean, false),
    ],
    true,
);

fn profile_input(input: Value) -> Result<(Option<String>, bool), Failure> {
    let input = checked(PROFILE, input)?;
    Ok((text(&input["id"]), input["unread"] == true))
}

pub(super) async fn open_user(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    // First start uses the unbound deployment key to discover that no profile exists.
    let (target, unread) = profile_input(action_body(headers, body)?)?;
    let Some(data) = crate::profile::open(
        &*ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
            .await?,
        &actor,
        target.as_deref(),
        unread,
    )
    .await
    .map_err(crate::internal)?
    else {
        let id = target.unwrap_or_default();
        return Err((
            422,
            json!({"ok":false,"problems":[{"code":"not_found","message":format!("No user with id '{id}'."),"path":"id"}]}),
        ));
    };
    Ok(json!({"ok":true,"data":data}))
}
const USER_SEARCH: Rule = Object(
    &[
        Field("ids", Array(&Text, false), false),
        Field("kind", Enum(&["human", "ai"]), false),
        Field("teamId", Text, false),
        Field("name", Nonempty, false),
        Field("ownerUserId", Text, false),
        Field(
            "status",
            Enum(&["active", "idle", "inactive", "retired"]),
            false,
        ),
        Field("discipline", Nonempty, false),
        Field(
            "limit",
            Integer {
                min: 1,
                max: Some(500),
            },
            false,
        ),
        Field("runs", Boolean, false),
    ],
    true,
);

pub(super) async fn search_users(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let input = action_input(headers, body, &actor, |v| checked(USER_SEARCH, v))?;
    let rows = crate::directory::rows(
        &*ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
            .await?,
        &input,
        true,
    )
    .await
    .map_err(crate::internal)?;
    Ok(json!({"ok":true,"data":rows}))
}

const TASK_SEARCH: Rule = Object(
    &[
        Field("ids", Array(&Text, false), false),
        Field("excludeIds", Array(&Text, false), false),
        Field("parentTaskId", Nullable(&Text), false),
        Field("ownerAgentId", Text, false),
        Field("startedBy", Text, false),
        Field("state", crate::task_input::TASK_STATES, false),
        Field("teamId", Text, false),
        Field("threadId", Text, false),
        Field("text", Text, false),
        Field("excludeKilled", Boolean, false),
        Field("limit", Positive, false),
    ],
    true,
);

pub(super) async fn search_tasks(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let input = action_input(headers, body, &actor, |v| checked(TASK_SEARCH, v))?;
    let mut db = ws.inbox.reader().await;
    let tx = ws.snapshot(&mut db, &actor, &hash).await?;
    let mut tasks = crate::task_rows::rows(tx.client(), &input)
        .await
        .map_err(crate::internal)?;
    crate::task_search::annotate(tx.client(), &actor, &mut tasks)
        .await
        .map_err(crate::internal)?;
    Ok(json!({"ok":true,"data":tasks}))
}

pub(super) async fn edit_user(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let key = receipts::key(headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::user_input::parse(v).map_err(validation)
    })?;
    let problems = crate::user_rules::problems(&input);
    if !problems.is_empty() {
        return Err(refused(problems));
    }
    if input["id"] == "system:propagation" {
        return Err(refused(vec![
            json!({"code":"system_actor","message":"HyperIdle's own voice cannot be edited."}),
        ]));
    }
    save_user(ws, actor, hash, input, false, key).await
}

pub(super) async fn claim_agent(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let id = action_input(headers, body, &actor, id_input)?;
    save_user(ws, actor, hash, json!({"id":id,"key":"new"}), true, None).await
}

async fn save_user(
    ws: &Workspace,
    actor: String,
    hash: String,
    input: Value,
    automatic: bool,
    key: Option<String>,
) -> Result<Value, Failure> {
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let receipt = Receipt::new(key, "edit_user", &input);
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        return Ok(json!({"ok":true,"data":data}));
    }
    // Take the same table lock order as join/logout before locking any users row.
    tx.batch_execute("LOCK TABLE users IN ROW EXCLUSIVE MODE")
        .await
        .map_err(crate::internal)?;
    let device = if ws.issuer.is_some() && input["id"].is_string() && input["key"] == "new" {
        let row = tx
            .query_opt(
                "SELECT key_hash FROM device_sessions WHERE key_hash=$1 OR key_hash=(
            SELECT runner_device_hash FROM users WHERE id=$2 AND key_hash=$1 AND kind='ai'
        ) FOR KEY SHARE",
                &[&hash, &actor],
            )
            .await
            .map_err(crate::internal)?
            .ok_or_else(unauthorized)?;
        Some(row.get::<_, String>(0))
    } else {
        None
    };
    if automatic {
        // Lock before checking for an existing key. Only an explicit move can replace one.
        let id = input["id"]
            .as_str()
            .ok_or_else(|| crate::unexpected("claim_agent: missing validated user id"))?;
        let eligible = tx
            .query_opt(
                "SELECT 1 FROM users a WHERE a.id=$1 AND a.id<>'system:propagation' AND a.kind='ai'
            AND a.role<>'system' AND a.status IN ('active','idle') AND a.key_hash IS NULL
            AND EXISTS (SELECT 1 FROM users p WHERE p.id=$2 AND p.kind='human')
            AND (a.owner_user_id=$2 OR (a.owner_user_id IS NULL AND EXISTS (
                SELECT 1 FROM user_teams m JOIN user_teams r USING(team_id)
                WHERE m.user_id=a.id AND r.user_id=$2 AND r.is_default_runner)))
            FOR NO KEY UPDATE OF a",
                &[&id, &actor],
            )
            .await
            .map_err(crate::internal)?;
        if eligible.is_none() {
            tx.rollback().await.map_err(crate::internal)?;
            return Ok(json!({"ok":true,"data":{"key":null}}));
        }
    }
    let saved = match crate::user_edit::write(&tx, &actor, &input, &now()).await {
        Ok(saved) => saved,
        Err(err) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(match err {
                crate::user_edit::Error::Problems(p) => refused(p),
                crate::user_edit::Error::Unavailable => server_error(),
            });
        }
    };
    if let Some(device) = device.filter(|_| !saved.failed) {
        let id = input["id"]
            .as_str()
            .ok_or_else(|| crate::unexpected("save_user: missing validated user id"))?;
        tx.execute(
            "UPDATE users SET runner_device_hash=$2 WHERE id=$1",
            &[&id, &device],
        )
        .await
        .map_err(crate::internal)?;
    }
    if !saved.failed {
        receipt.keep(&tx, &actor, &saved.data).await?;
    }
    let (failed, data) = (saved.failed, saved.data.clone());
    let mut said = Said::default();
    saved.said(&mut said);
    ws.inbox.commit(tx, said).await.map_err(crate::internal)?;
    drop(db);
    if failed {
        return Err(server_error());
    }
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn open_task(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let id = action_input(headers, body, &actor, id_input)?;
    let Some(data) = crate::task_view::open(
        ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
            .await?
            .client(),
        &actor,
        &id,
    )
    .await
    .map_err(crate::internal)?
    else {
        return Err((
            422,
            json!({"ok":false,"problems":[{"code":"not_found","message":format!("Task {id} not found")}]}),
        ));
    };
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn search_documents(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let view = match headers.get("x-hyperidle-document-view") {
        Some(b"titles") => crate::document_rows::TITLES,
        Some(b"list") => crate::document_rows::LIST,
        _ => crate::document_rows::PROJECTION,
    };
    let input = action_input(headers, body, &actor, |v| {
        crate::document_input::parse(v).map_err(validation)
    })?;
    let problems = crate::document_input::problems(&input);
    if !problems.is_empty() {
        return Err(refused(problems));
    }
    let data = if let Some(session) = input.get("forSession") {
        let mut db = ws.inbox.db.write().await;
        let tx = db.read_committed().await.map_err(crate::internal)?;
        let result = crate::documents::session(&tx, &actor, session).await;
        match result {
            Ok(data) => {
                tx.commit().await.map_err(crate::internal)?;
                data
            }
            Err(error) => {
                let _ = tx.rollback().await;
                return Err(crate::internal(error));
            }
        }
    } else {
        crate::document_rows::search(
            &*ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
                .await?,
            &actor,
            &input,
            view,
        )
        .await
        .map_err(crate::internal)?
    };
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn open_document(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let input = action_input(headers, body, &actor, |v| {
        crate::input::by_id(v).map_err(validation)
    })?;
    let id = input["id"].as_str().unwrap();
    let data = crate::documents::open(&*ws.inbox.db.read().await, &actor, id)
        .await
        .map_err(crate::internal)?
        .ok_or_else(|| {
            refused(vec![
                json!({"code":"not_found","message":format!("Document {id} not found")}),
            ])
        })?;
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn adjust_thread(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let key = receipts::key(headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::adjust::parse(v).map_err(validation)
    })?;
    let problems = crate::adjust::problems(&input);
    if !problems.is_empty() {
        return Err(refused(problems));
    }
    let receipt = Receipt::new(key, "adjust_thread", &input);
    let data = write(ws, &actor, receipt, async |tx| {
        let (id, events) = crate::adjust::write(tx, &actor, &input, &now()).await?;
        let view = crate::conversations::after_write(tx, &actor, &id)
            .await
            .map_err(crate::changes::Error::from)?;
        Ok(crate::changes::Saved { view, events }.answer())
    })
    .await?;
    Ok(json!({"ok":true,"data":data}))
}

/// One write. A request answered before under its key is answered the same again; anything
/// else is `work`'s to do, and what it refuses leaves nothing behind. Tells of the change as it
/// commits it.
async fn write(
    ws: &Workspace,
    actor: &str,
    receipt: Receipt,
    work: impl AsyncFnOnce(&Transaction<'_>) -> Result<(Value, Effects), Failure>,
) -> Result<Value, Failure> {
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    if let Some(data) = receipt.seen(&tx, actor).await? {
        return Ok(data);
    }
    let (data, effects) = match work(&tx).await {
        Ok(done) => done,
        Err(failure) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(failure);
        }
    };
    receipt.keep(&tx, actor, &data).await?;
    let mut said = Said::default();
    said.effects(effects);
    ws.inbox.commit(tx, said).await.map_err(crate::internal)?;
    Ok(data)
}

fn run_header(headers: &Headers) -> Value {
    let mut runs = headers.all("x-hyperidle-run");
    let Some(raw) = runs
        .next()
        .filter(|_| runs.next().is_none())
        .and_then(|h| serde_json::from_slice::<Value>(h).ok())
    else {
        return Value::Null;
    };
    let field = |k: &str| raw.get(k).and_then(Value::as_str).filter(|s| !s.is_empty());
    let Some(session_id) = field("sessionId") else {
        return Value::Null;
    };
    json!({"sessionId": session_id, "taskId": field("taskId"), "threadId": field("threadId")})
}
pub(super) async fn send_message(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let run = run_header(headers);
    let input = action_input(headers, body, &actor, |v| {
        crate::send_input::parse(v).map_err(validation)
    })?;
    // A sent message carries its own key, in its words.
    let receipt = Receipt::new(None, "send_message", &input);
    let data = write(ws, &actor, receipt, async |tx| {
        Ok(crate::send::write(tx, &actor, &input, &run, &now()).await?)
    })
    .await?;
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn edit_document(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let run = run_header(headers);
    let key = receipts::key(headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::document_input::edit(v).map_err(validation)
    })?;
    let receipt = Receipt::new(key, "edit_document", &input);
    let data = write(ws, &actor, receipt, async |tx| {
        let saved = crate::document_edit::write(tx, &actor, &input, &run, &now()).await?;
        Ok(saved.answer())
    })
    .await?;
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn type_document(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let key = receipts::key(headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::document_input::typing(v).map_err(validation)
    })?;
    let receipt = Receipt::new(key, "type_document", &input);
    let data = write(ws, &actor, receipt, async |tx| {
        Ok(crate::document_typing::write(tx, &actor, &input, &now()).await?)
    })
    .await?;
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn open_thread(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    conversations(ws, actor, hash, headers, body, true).await
}

pub(super) async fn search_threads(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    conversations(ws, actor, hash, headers, body, false).await
}

async fn conversations(
    ws: &Workspace,
    actor: String,
    hash: String,
    headers: &Headers,
    body: Result<Vec<u8>, BodyError>,
    open: bool,
) -> Result<Value, Failure> {
    let parse = if open {
        crate::input::by_id
    } else {
        crate::conversations::parse
    };
    let input = action_input(headers, body, &actor, |v| parse(v).map_err(validation))?;
    let data = crate::conversations::search(
        &ws.snapshot(&mut *ws.inbox.reader().await, &actor, &hash)
            .await?,
        &actor,
        &input,
        open,
    )
    .await;
    let Some(data) = data.map_err(crate::internal)? else {
        return Err(refused(vec![json!({
            "code": "not_found",
            "message": format!("Thread {} not found", input["id"].as_str().unwrap())
        })]));
    };
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn edit_task(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let key = receipts::key(headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::task_input::parse(v).map_err(validation)
    })?;
    let receipt = Receipt::new(key, "edit_task", &input);
    let data = write(ws, &actor, receipt, async |tx| {
        Ok(crate::task_edit::write(tx, &actor, &input, &now()).await?)
    })
    .await?;
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn edit_workflow(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let key = receipts::key(headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::workflow_input::parse(v).map_err(validation)
    })?;
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let receipt = Receipt::new(key, "edit_workflow", &input);
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        return Ok(json!({"ok":true,"data":data}));
    }
    let (views, effects) =
        crate::workflow_edit::write(&tx, &actor, &input, std::time::SystemTime::now()).await?;
    let views = views.map(Value::Array);
    if let Ok(views) = &views {
        receipt.keep(&tx, &actor, views).await?;
    }
    // What was saved before a refused item stays, with its live updates.
    let mut said = Said::default();
    said.effects(effects);
    ws.inbox.commit(tx, said).await.map_err(crate::internal)?;
    drop(db);
    Ok(json!({"ok":true,"data":views?}))
}

pub(super) async fn search_plugins(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let input = action_input(headers, body, &actor, |v| {
        plugins::parse(v).map_err(validation)
    })?;
    let mut db = ws.inbox.reader().await;
    let tx = ws.snapshot(&mut db, &actor, &hash).await?;
    let rows = plugins::installed(&tx, &actor, None)
        .await
        .map_err(crate::internal)?;
    let teams = tx
        .query("SELECT team_id FROM user_teams WHERE user_id=$1", &[&actor])
        .await
        .map_err(crate::internal)?
        .into_iter()
        .map(|row| row.try_get::<_, String>(0))
        .collect::<Result<Vec<_>, _>>()
        .map_err(crate::internal)?;
    drop(tx);
    drop(db);
    let bundles = ws.bundles.clone();
    let data = tokio::task::spawn_blocking(move || plugins::list(rows, &input, &teams, bundles))
        .await
        .map_err(crate::internal)?;
    Ok(json!({"ok":true,"data":data}))
}

pub(super) async fn edit_plugin(
    ws: &Workspace,
    Person { id: actor, .. }: Person,
    Sent { headers, body }: Sent<'_>,
) -> Result<Value, Failure> {
    let key = receipts::key(headers)?;
    let input = action_input(headers, body, &actor, |v| {
        plugin_input::parse(v).map_err(validation)
    })?;
    let problems = plugin_input::problems(&input);
    if !problems.is_empty() {
        return Err(refused(problems));
    }
    let failed =
        |message: String| refused(vec![json!({"code":"install_failed","message":message})]);
    let unknown_team = |team: &str| {
        refused(vec![
            json!({"code":"unknown_team","message":format!("No team \"{team}\" to install the plugin for."),"path":"source.scope.teamId"}),
        ])
    };
    let keyed = key.is_some();
    let receipt = Receipt::new(key, "edit_plugin", &input);
    // An answered install does not need its source again. Without a key none was.
    if keyed {
        let mut db = ws.inbox.db.write().await;
        let tx = db.transaction().await.map_err(crate::internal)?;
        if let Some(data) = receipt.seen(&tx, &actor).await? {
            drop(tx);
            drop(db);
            return installed(data).await;
        }
    }
    let snapshot = if let Some(source) = input.get("source") {
        if source["kind"] != "bundled" && ws.issuer.is_some() {
            return Err(failed(
                "On a shared server only bundled plugins can be installed.".into(),
            ));
        }
        let team = source["scope"]["teamId"]
            .as_str()
            .ok_or_else(|| crate::unexpected("edit_plugin: missing validated teamId"))?;
        if ws
            .inbox
            .db
            .read()
            .await
            .query_opt("SELECT 1 FROM teams WHERE id=$1", &[&team])
            .await
            .map_err(crate::internal)?
            .is_none()
        {
            return Err(unknown_team(team));
        }
        let bundles = ws.bundles.clone();
        let source = source.clone();
        Some(
            tokio::task::spawn_blocking(move || plugin_files::stage(source, bundles))
                .await
                .map_err(crate::internal)?
                .map_err(failed)?,
        )
    } else {
        None
    };
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        drop(tx);
        drop(db);
        return installed(data).await;
    }
    let saved = match plugin_edit::write(&tx, &actor, &input, snapshot.as_ref()).await {
        Ok(Some(saved)) => saved,
        // The plugin's row stands though what it adds did not.
        Ok(None) => {
            tx.commit().await.map_err(crate::internal)?;
            return Err(server_error());
        }
        Err(e) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(e.into());
        }
    };
    receipt.keep(&tx, &actor, &saved.view).await?;
    let mut said = Said::default();
    for event in saved.events {
        said.event(event);
    }
    ws.inbox.commit(tx, said).await.map_err(crate::internal)?;
    drop(db);
    installed(saved.view).await
}

/// Answers with the plugin and whether its source is still there right now.
async fn installed(mut view: Value) -> Result<Value, Failure> {
    let data = tokio::task::spawn_blocking(move || {
        plugins::decorate(&mut view);
        view
    })
    .await
    .map_err(crate::internal)?;
    Ok(json!({"ok":true,"data":data}))
}
