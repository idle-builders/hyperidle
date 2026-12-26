mod read_input;
use super::*;
use crate::receipts::{self, Receipt};
use crate::workflows::Search;
use axum::{
    body::Bytes,
    extract::rejection::BytesRejection,
    http::{HeaderMap, header},
};

fn invalid_type(expected: &str, path: Value, value: &Value) -> Value {
    let received = match value {
        Value::String(_) => "string",
        Value::Number(_) => "number",
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    json!({"code":"invalid_type","expected":expected,"path":path,"message":format!("Invalid input: expected {expected}, received {received}")})
}
fn validation(issues: Vec<Value>) -> Failure {
    (
        StatusCode::BAD_REQUEST,
        Json(
            json!({"error":"Validation failed","code":"VALIDATION_ERROR","details":{"issues":issues}}),
        ),
    )
}
/// The media types the old server read a body from.
fn is_json_content_type(headers: &HeaderMap) -> bool {
    let Some(raw) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    else {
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
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    if actor.is_empty() {
        return Err(no_person());
    }
    let input = action_body(headers, body)?;
    request_input(&input)?;
    let mut db = ws.inbox.db.write().await;
    let tx = db
        .build_transaction()
        .read_only(true)
        .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
        .start()
        .await
        .map_err(crate::internal)?;
    let result = crate::requests::list(&tx, &actor, &input).await;
    tx.rollback().await.map_err(crate::internal)?;
    drop(db);
    let data = result.map_err(crate::internal)?;
    Ok(Json(json!({"ok":true,"data":data})))
}

fn is_iso_datetime(s: &str) -> bool {
    s.as_bytes().get(10) == Some(&b'T')
        && !s.ends_with('z')
        && s.as_bytes().get(17..19) != Some(b"60")
        && time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).is_ok()
}

fn request_input(input: &Value) -> Result<(), Failure> {
    let Some(m) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), input)]));
    };
    let mut issues = vec![];
    if let Some(v) = m.get("limit") {
        match v.as_f64() {
            None => issues.push(invalid_type("number", json!(["limit"]), v)),
            Some(n) if n.fract() != 0. => issues.push(json!({"code":"invalid_type","expected":"int","format":"safeint","path":["limit"],"message":"Invalid input: expected int, received number"})),
            Some(n) if n < 1. => issues.push(json!({"origin":"number","code":"too_small","minimum":1,"inclusive":true,"path":["limit"],"message":"Too small: expected number to be >=1"})),
            Some(n) if n > 50. => issues.push(json!({"origin":"number","code":"too_big","maximum":50,"inclusive":true,"path":["limit"],"message":"Too big: expected number to be <=50"})),
            _ => {}
        }
    }
    if let Some(c) = m.get("before") {
        if let Some(obj) = c.as_object() {
            for key in ["createdAt", "messageId"] {
                let path = json!(["before", key]);
                match obj.get(key) {
                    None => issues.push(json!({"code":"invalid_type","expected":"string","path":path,"message":"Invalid input: expected string, received undefined"})),
                    Some(Value::String(s)) if key == "createdAt" => {
                        if !is_iso_datetime(s) {
                            issues.push(json!({"code":"invalid_format","origin":"string","format":"datetime","message":"Invalid ISO datetime","path":path}));
                        }
                    }
                    Some(Value::String(s)) => {
                        if s.is_empty() {
                            issues.push(json!({"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":path,"message":"Too small: expected string to have >=1 characters"}));
                        }
                    }
                    Some(v) => issues.push(invalid_type("string", path, v)),
                }
            }
            let n = issues.len();
            check_keys(obj, &["createdAt", "messageId"], &mut issues);
            if n < issues.len() {
                issues[n]["path"] = json!(["before"])
            }
        } else {
            issues.push(invalid_type("object", json!(["before"]), c))
        }
    }
    check_keys(m, &["limit", "before"], &mut issues);
    if issues.is_empty() {
        Ok(())
    } else {
        Err(validation(issues))
    }
}
fn parse_search(input: Value) -> Result<Search, Failure> {
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), &input)]));
    };
    let mut issues = Vec::new();
    let mut list = |field: &str| {
        let value = map.get(field)?;
        let Some(items) = value.as_array() else {
            issues.push(invalid_type("array", json!([field]), value));
            return None;
        };
        let mut out = Vec::new();
        for (i, item) in items.iter().enumerate() {
            if let Some(s) = item.as_str() {
                out.push(s.to_owned())
            } else {
                issues.push(invalid_type("string", json!([field, i]), item));
            }
        }
        Some(out)
    };
    let ids = list("ids");
    let team_ids = list("teamIds");
    let agent_id = map.get("agentId").and_then(|v| match v.as_str() {
        Some(s) => Some(s.to_owned()),
        None => {
            issues.push(invalid_type("string", json!(["agentId"]), v));
            None
        }
    });
    check_keys(map, &["ids", "teamIds", "agentId"], &mut issues);
    if issues.is_empty() {
        Ok(Search {
            ids,
            team_ids,
            agent_id,
        })
    } else {
        Err(validation(issues))
    }
}

pub(super) async fn search_workflows(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let search = action_input(headers, body, &actor, parse_search)?;
    let rows = crate::workflows::search(&*ws.inbox.db.read().await, &actor, search)
        .await
        .map_err(crate::internal)?;
    Ok(Json(json!({"ok":true,"data":rows})))
}

fn check_keys(map: &serde_json::Map<String, Value>, allowed: &[&str], issues: &mut Vec<Value>) {
    let keys: Vec<_> = map
        .keys()
        .filter(|k| !allowed.contains(&k.as_str()))
        .collect();
    if !keys.is_empty() {
        let plural = if keys.len() > 1 { "s" } else { "" };
        let names = keys
            .iter()
            .map(|k| serde_json::to_string(k).expect("string"))
            .collect::<Vec<_>>()
            .join(", ");
        issues.push(json!({"code":"unrecognized_keys","keys":keys,"path":[],"message":format!("Unrecognized key{plural}: {names}")}));
    }
}
pub(super) async fn read_message(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    read(ws, actor, headers, body, true).await
}
pub(super) async fn read_window(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    read(ws, actor, headers, body, false).await
}
async fn read(
    ws: Workspace,
    actor: String,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
    single: bool,
) -> Result<Json<Value>, Failure> {
    use crate::reads::ResultBody::*;
    if actor.is_empty() {
        return Err(no_person());
    }
    let input = action_body(headers, body)?;
    read_input::parse(&input, single)?;
    let mut db = ws.inbox.db.write().await;
    let tx = db
        .build_transaction()
        .read_only(true)
        .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
        .start()
        .await
        .map_err(crate::internal)?;
    let result = crate::reads::read(&tx, &actor, &input, single).await;
    tx.rollback().await.map_err(crate::internal)?;
    drop(db);
    let fail = |code: &str, message: &str| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"ok":false,"problems":[{"code":code,"message":message}]})),
        )
    };
    let data = match result.map_err(crate::internal)? {
        Missing => return Err(fail("not_found", "Not found")),
        AnchorMissing => return Err(fail("anchor_missing", "Message anchor not found")),
        Found(data) => data,
    };
    let body = json!({"ok":true,"data":data});
    if single && body.to_string().len() > 8 * 1024 * 1024 {
        return Err(fail(
            "message_too_large",
            "Message exceeds the read size limit.",
        ));
    }
    Ok(Json(body))
}

fn no_person() -> Failure {
    (
        StatusCode::FORBIDDEN,
        Json(
            json!({"ok":false,"problems":[{"code":"no_person","message":"This key belongs to no one yet. Start HyperIdle or join a team first."}]}),
        ),
    )
}

fn action_input<T>(
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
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
fn session_input(input: Value) -> Result<crate::sessions::Search, Failure> {
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), &input)]));
    };
    let mut issues = Vec::new();
    let mut string = |name: &str| {
        map.get(name).and_then(|v| {
            if !v.is_string() {
                issues.push(invalid_type("string", json!([name]), v));
            }
            v.as_str().map(str::to_owned)
        })
    };
    let task_id = string("taskId");
    let thread_id = string("threadId");
    let agent_id = string("agentId");
    let state=map.get("state").and_then(|v|match v.as_str(){
 Some(s @ ("queued"|"running"|"ended"))=>Some(s.to_owned()),
 _=>{
issues.push(json!({
"code":"invalid_value",
"values":["queued","running","ended"],"path":["state"],"message":"Invalid option: expected one of \"queued\"|\"running\"|\"ended\""}));
None
}
 });
    let with_handover_notes = match map.get("withHandoverNotes") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(v) => {
            issues.push(invalid_type("boolean", json!(["withHandoverNotes"]), v));
            false
        }
    };
    let mut limit = 50;
    if let Some(v) = map.get("limit") {
        match v.as_f64() {
            None => issues.push(invalid_type("number", json!(["limit"]), v)),
            Some(n) if n.fract() != 0. => {
                let mut issue = invalid_type("int", json!(["limit"]), v);
                issue["format"] = json!("safeint");
                issues.push(issue);
            }
            Some(n) if n < 1. => issues.push(json!({
"origin":"number","code":"too_small","minimum":1,
"inclusive":true,"path":["limit"],"message":"Too small: expected number to be >=1"})),
            Some(n) if n > 100. => issues.push(json!({
"origin":"number","code":"too_big","maximum":100,
"inclusive":true,"path":["limit"],"message":"Too big: expected number to be <=100"})),
            Some(n) => limit = n as usize,
        }
    }
    check_keys(
        map,
        &[
            "taskId",
            "threadId",
            "agentId",
            "state",
            "withHandoverNotes",
            "limit",
        ],
        &mut issues,
    );
    if !issues.is_empty() {
        return Err(validation(issues));
    }
    Ok(crate::sessions::Search {
        task_id,
        thread_id,
        agent_id,
        state,
        with_handover_notes,
        limit,
    })
}

pub(super) async fn search_sessions(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let search = action_input(headers, body, &actor, session_input)?;
    let rows = crate::sessions::search(&*ws.inbox.db.read().await, &actor, search)
        .await
        .map_err(crate::internal)?;
    Ok(Json(json!({"ok":true,"data":rows})))
}
fn id_input(input: Value) -> Result<String, Failure> {
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), &input)]));
    };
    let mut issues = vec![];
    let id = match map.get("id") {
        Some(Value::String(s)) => s.as_str(),
        Some(v) => {
            issues.push(invalid_type("string", json!(["id"]), v));
            ""
        }
        None => {
            issues.push(json!({"code":"invalid_type","expected":"string","path":["id"],"message":"Invalid input: expected string, received undefined"}));
            ""
        }
    };
    check_keys(map, &["id"], &mut issues);
    if issues.is_empty() {
        Ok(id.into())
    } else {
        Err(validation(issues))
    }
}

pub(super) async fn stop_session(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    use crate::stop::Outcome::*;
    let id = action_input(headers, body, &actor, id_input)?;
    let problem = |code: &str, message: &str| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({"ok":false,"problems":[{"code":code,"message":message}]})),
        )
    };
    match crate::stop::request(&*ws.inbox.db.read().await, &actor, &id, &now())
        .await
        .map_err(crate::internal)?
    {
        Inserted { agent, inbox_id } => ws.inbox.inserted(agent, inbox_id),
        Unchanged => {}
        MissingSession => return Err(problem("not_found", "Session not found.")),
        MissingAgent => return Err(problem("not_found", "Agent not found.")),
        Forbidden => {
            return Err(problem(
                "forbidden",
                "Only the agent's owner or a team member may stop it.",
            ));
        }
    }
    Ok(Json(json!({"ok":true,"data":null})))
}

const UUID_PATTERN: &str = "/^([0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[1-8][0-9a-fA-F]{3}-[89abAB][0-9a-fA-F]{3}-[0-9a-fA-F]{12}|00000000-0000-0000-0000-000000000000|ffffffff-ffff-ffff-ffff-ffffffffffff)$/";

fn report_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
        && (matches!(b[14], b'1'..=b'8')
            && matches!(b[19].to_ascii_lowercase(), b'8' | b'9' | b'a' | b'b')
            || s == "00000000-0000-0000-0000-000000000000"
            || s == "ffffffff-ffff-ffff-ffff-ffffffffffff")
}

fn report_input(input: Value) -> Result<Value, Failure> {
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), &input)]));
    };
    let mut issues = Vec::new();
    for name in [
        "id",
        "reportId",
        "taskId",
        "threadId",
        "failureReason",
        "handoverNotes",
        "tokensJson",
    ] {
        match map.get(name){
 None if name=="id"=>issues.push(json!({"code":"invalid_type","expected":"string","path":[name],"message":"Invalid input: expected string, received undefined"})),
 None=>{},
 Some(Value::Null) if !matches!(name,"id"|"reportId")=>{},
 Some(Value::String(s)) if name=="reportId" && !report_uuid(s)=>issues.push(json!({"code":"invalid_format","format":"uuid","origin":"string","path":[name],"message":"Invalid UUID","pattern":UUID_PATTERN})),
 Some(v) if !v.is_string()=>issues.push(invalid_type("string",json!([name]),v)),
 _=>{}
 }
    }
    for (name, options) in [
        ("state", &["queued", "running", "ended"][..]),
        ("outcome", &["completed", "failed", "stopped", "paused"][..]),
    ] {
        if name == "outcome" && input[name].is_null() {
            continue;
        }
        if !input[name].as_str().is_some_and(|s| options.contains(&s)) {
            let choices = options
                .iter()
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
                .join("|");
            issues.push(json!({"code":"invalid_value","values":options,"path":[name],"message":format!("Invalid option: expected one of {choices}")}));
        }
    }
    if let Some(v) = map.get("attempt") {
        match v.as_f64() {
            None => issues.push(invalid_type("number", json!(["attempt"]), v)),
            Some(n) if n.fract() != 0. => {
                let mut issue = invalid_type("int", json!(["attempt"]), v);
                issue["format"] = json!("safeint");
                issues.push(issue);
            }
            Some(n) => {
                if n < -9007199254740991. {
                    issues.push(json!({"origin":"int","code":"too_small","minimum":-9007199254740991_i64,"note":"Integers must be within the safe integer range.","inclusive":true,"path":["attempt"],"message":"Too small: expected int to be >=-9007199254740991"}));
                }
                if n < 1. {
                    issues.push(json!({"origin":"number","code":"too_small","minimum":1,"inclusive":true,"path":["attempt"],"message":"Too small: expected number to be >=1"}));
                } else if n > 9007199254740991. {
                    issues.push(json!({"origin":"int","code":"too_big","maximum":9007199254740991_i64,"note":"Integers must be within the safe integer range.","inclusive":true,"path":["attempt"],"message":"Too big: expected int to be <=9007199254740991"}));
                }
            }
        }
    }
    check_keys(
        map,
        &[
            "id",
            "reportId",
            "taskId",
            "threadId",
            "state",
            "outcome",
            "attempt",
            "failureReason",
            "handoverNotes",
            "tokensJson",
        ],
        &mut issues,
    );
    if issues.is_empty() {
        Ok(input)
    } else {
        Err(validation(issues))
    }
}

pub(super) async fn edit_session(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, hash)): Extension<AuthenticatedUser>,
    Extension(credential): Extension<Credential>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let input = action_input(headers, body, &actor, report_input)?;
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
    let Some((session, applied)) = crate::report::record(tx, &actor, &input, &now())
        .await
        .map_err(crate::internal)?
    else {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(
                json!({"ok":false,"problems":[{"code":"forbidden","message":"You may only manage your own sessions."}]}),
            ),
        ));
    };
    drop(db);
    if applied {
        ws.inbox.changed("sessions:running".into());
        for (name, kind) in [("taskId", "task"), ("threadId", "thread")] {
            if let Some(id) = session[name].as_str().filter(|s| !s.is_empty()) {
                ws.inbox.changed(format!("{kind}:{id}"));
            }
        }
    }
    Ok(Json(json!({"ok":true,"data":session})))
}

fn action_body(headers: HeaderMap, body: Result<Bytes, BytesRejection>) -> Result<Value, Failure> {
    if !is_json_content_type(&headers) {
        return Ok(json!({}));
    }
    // Malformed JSON was an unexpected failure to the old server.
    let bytes = body.map_err(crate::internal)?;
    serde_json::from_slice(&bytes).map_err(crate::internal)
}

fn profile_input(input: Value) -> Result<(Option<String>, bool), Failure> {
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), &input)]));
    };
    let mut issues = vec![];
    if let Some(v) = map.get("id") {
        match v.as_str(){
 None=>issues.push(invalid_type("string",json!(["id"]),v)),
 Some("")=>issues.push(json!({"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":["id"],"message":"Too small: expected string to have >=1 characters"})),
 _=>{}
 }
    }
    if let Some(v) = map.get("unread")
        && !v.is_boolean()
    {
        issues.push(invalid_type("boolean", json!(["unread"]), v));
    }
    check_keys(map, &["id", "unread"], &mut issues);
    if issues.is_empty() {
        Ok((
            input["id"].as_str().map(str::to_owned),
            input["unread"] == true,
        ))
    } else {
        Err(validation(issues))
    }
}

pub(super) async fn open_user(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    // First start uses the unbound deployment key to discover that no profile exists.
    let (target, unread) = profile_input(action_body(headers, body)?)?;
    let Some(data) = crate::profile::open(
        &*ws.inbox.db.read().await,
        &actor,
        target.as_deref(),
        unread,
    )
    .await
    .map_err(crate::internal)?
    else {
        let id = target.unwrap_or_default();
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(
                json!({"ok":false,"problems":[{"code":"not_found","message":format!("No user with id '{id}'."),"path":"id"}]}),
            ),
        ));
    };
    Ok(Json(json!({"ok":true,"data":data})))
}
fn directory_input(input: Value) -> Result<Value, Failure> {
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), &input)]));
    };
    let mut issues = vec![];
    if let Some(ids) = map.get("ids") {
        if let Some(items) = ids.as_array() {
            for (i, item) in items.iter().enumerate() {
                if !item.is_string() {
                    issues.push(invalid_type("string", json!(["ids", i]), item));
                }
            }
        } else {
            issues.push(invalid_type("array", json!(["ids"]), ids));
        }
    }
    for (field, options) in [
        ("kind", &["human", "ai"][..]),
        ("status", &["active", "idle", "inactive", "retired"][..]),
    ] {
        if let Some(v) = map.get(field)
            && !v.as_str().is_some_and(|s| options.contains(&s))
        {
            let choices = options
                .iter()
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
                .join("|");
            issues.push(json!({"code":"invalid_value","values":options,"path":[field],"message":format!("Invalid option: expected one of {choices}")}));
        }
    }
    for name in ["teamId", "ownerUserId", "name", "discipline"] {
        if let Some(v) = map.get(name) {
            if !v.is_string() {
                issues.push(invalid_type("string", json!([name]), v));
            } else if matches!(name, "name" | "discipline") && v == "" {
                issues.push(json!({"origin":"string","code":"too_small","minimum":1,"inclusive":true,"path":[name],"message":"Too small: expected string to have >=1 characters"}));
            }
        }
    }
    if let Some(v) = map.get("runs")
        && !v.is_boolean()
    {
        issues.push(invalid_type("boolean", json!(["runs"]), v));
    }
    if let Some(v) = map.get("limit") {
        match v.as_f64() {
            None => issues.push(invalid_type("number", json!(["limit"]), v)),
            Some(n) if n.fract() != 0. => {
                let mut issue = invalid_type("int", json!(["limit"]), v);
                issue["format"] = json!("safeint");
                issues.push(issue);
            }
            Some(n) if n < 1. => issues.push(json!({"origin":"number","code":"too_small","minimum":1,"inclusive":true,"path":["limit"],"message":"Too small: expected number to be >=1"})),
            Some(n) if n > 500. => issues.push(json!({"origin":"number","code":"too_big","maximum":500,"inclusive":true,"path":["limit"],"message":"Too big: expected number to be <=500"})),
            _ => {}
        }
    }
    check_keys(
        map,
        &[
            "ids",
            "kind",
            "teamId",
            "name",
            "ownerUserId",
            "status",
            "discipline",
            "limit",
            "runs",
        ],
        &mut issues,
    );
    if issues.is_empty() {
        Ok(input)
    } else {
        Err(validation(issues))
    }
}

pub(super) async fn search_users(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let input = action_input(headers, body, &actor, directory_input)?;
    let mut rows = crate::directory::rows(&*ws.inbox.db.read().await, &input)
        .await
        .map_err(crate::internal)?;
    let collator = icu_collator::Collator::try_new(Default::default(), Default::default())
        .map_err(crate::internal)?;
    rows.sort_by(|a, b| {
        collator.compare(
            a["name"].as_str().unwrap_or_default(),
            b["name"].as_str().unwrap_or_default(),
        )
    });
    let limit = input["limit"]
        .as_f64()
        .map(|n| n as usize)
        .unwrap_or(if input["runs"] == true {
            rows.len()
        } else {
            500
        });
    rows.truncate(limit);
    ws.inbox.add_presence(&mut rows);
    Ok(Json(json!({"ok":true,"data":rows})))
}

fn task_input(input: Value) -> Result<Value, Failure> {
    let Some(map) = input.as_object() else {
        return Err(validation(vec![invalid_type("object", json!([]), &input)]));
    };
    let mut issues = Vec::new();
    for name in ["ids", "excludeIds"] {
        if let Some(v) = map.get(name) {
            if let Some(items) = v.as_array() {
                for (i, item) in items.iter().enumerate() {
                    if !item.is_string() {
                        issues.push(invalid_type("string", json!([name, i]), item));
                    }
                }
            } else {
                issues.push(invalid_type("array", json!([name]), v));
            }
        }
    }
    for name in [
        "parentTaskId",
        "ownerAgentId",
        "startedBy",
        "teamId",
        "threadId",
        "text",
    ] {
        if let Some(v) = map.get(name)
            && !(v.is_string() || (name == "parentTaskId" && v.is_null()))
        {
            issues.push(invalid_type("string", json!([name]), v));
        }
    }
    use hyperidle_domain::transitions::TaskState::*;
    let states = [
        Proposed, Accepted, Hold, InProgress, Blocked, Review, Done, Killed,
    ]
    .map(|s| s.as_str());
    if let Some(v) = map.get("state")
        && !v.as_str().is_some_and(|s| states.contains(&s))
    {
        let choices = states
            .iter()
            .map(|s| format!("{s:?}"))
            .collect::<Vec<_>>()
            .join("|");
        issues.push(json!({"code":"invalid_value","values":states,"path":["state"],"message":format!("Invalid option: expected one of {choices}")}));
    }
    if let Some(v) = map.get("excludeKilled")
        && !v.is_boolean()
    {
        issues.push(invalid_type("boolean", json!(["excludeKilled"]), v));
    }
    if let Some(v) = map.get("limit") {
        match v.as_f64() {
            None => issues.push(invalid_type("number",json!(["limit"]),v)),
            Some(n) if n.fract() != 0. => {
                let mut issue = invalid_type("int",json!(["limit"]),v);
                issue["format"] = json!("safeint");
                issues.push(issue);
            }
            Some(n) if n < 1. => {
                if n < -9_007_199_254_740_991. {
                    issues.push(json!({
                        "origin":"int","code":"too_small","minimum":-9_007_199_254_740_991i64,
                        "note":"Integers must be within the safe integer range.",
                        "inclusive":true,"path":["limit"],"message":"Too small: expected int to be >=-9007199254740991"
                    }));
                }
                issues.push(json!({
                    "origin":"number","code":"too_small","minimum":0,"inclusive":false,
                    "path":["limit"],"message":"Too small: expected number to be >0"
                }));
            }
            Some(n) if n > 9_007_199_254_740_991. => issues.push(json!({
                "origin":"int","code":"too_big","maximum":9_007_199_254_740_991i64,
                "note":"Integers must be within the safe integer range.",
                "inclusive":true,"path":["limit"],"message":"Too big: expected int to be <=9007199254740991"
            })),
            _ => {}
        }
    }
    check_keys(
        map,
        &[
            "ids",
            "excludeIds",
            "parentTaskId",
            "ownerAgentId",
            "startedBy",
            "state",
            "teamId",
            "threadId",
            "text",
            "excludeKilled",
            "limit",
        ],
        &mut issues,
    );
    if issues.is_empty() {
        Ok(input)
    } else {
        Err(validation(issues))
    }
}
pub(super) async fn search_tasks(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let input = action_input(headers, body, &actor, task_input)?;
    let db = ws.inbox.db.read().await;
    let mut tasks = crate::task_rows::rows(&db, &input)
        .await
        .map_err(crate::internal)?;
    crate::task_search::annotate(&db, &actor, &mut tasks)
        .await
        .map_err(crate::internal)?;
    Ok(Json(json!({"ok":true,"data":tasks})))
}

pub(super) async fn edit_user(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, hash)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let key = receipts::key(&headers)?;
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
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, hash)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let id = action_input(headers, body, &actor, id_input)?;
    save_user(ws, actor, hash, json!({"id":id,"key":"new"}), true, None).await
}

async fn save_user(
    ws: Workspace,
    actor: String,
    hash: String,
    input: Value,
    automatic: bool,
    key: Option<String>,
) -> Result<Json<Value>, Failure> {
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let receipt = Receipt::new(key, "edit_user", &input);
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        return Ok(Json(json!({"ok":true,"data":data})));
    }
    let device = if ws.issuer.is_some() && input["id"].is_string() && input["key"] == "new" {
        // Take the same table lock order as logout, then hold the session until commit.
        tx.batch_execute("LOCK TABLE users IN ROW EXCLUSIVE MODE")
            .await
            .map_err(crate::internal)?;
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
            FOR UPDATE OF a",
                &[&id, &actor],
            )
            .await
            .map_err(crate::internal)?;
        if eligible.is_none() {
            tx.rollback().await.map_err(crate::internal)?;
            return Ok(Json(json!({"ok":true,"data":{"key":null}})));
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
    tx.commit().await.map_err(crate::internal)?;
    drop(db);
    for old in saved.revoked {
        ws.inbox.revoke(&old);
    }
    // Documents saved in later steps push before the user event (and still push if a subsequent step failed).
    for event in saved.events {
        event.publish(&ws.inbox);
    }
    for (person, id) in saved.notices {
        ws.inbox.inserted(person, id)
    }
    for topic in saved.topics {
        ws.inbox.changed(topic)
    }
    if saved.failed {
        return Err(server_error());
    }
    Ok(Json(json!({"ok":true,"data":saved.data})))
}

pub(super) async fn open_task(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let id = action_input(headers, body, &actor, id_input)?;
    let Some(data) = crate::task_view::open(&*ws.inbox.db.read().await, &actor, &id)
        .await
        .map_err(crate::internal)?
    else {
        return Err((
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(
                json!({"ok":false,"problems":[{"code":"not_found","message":format!("Task {id} not found")}]}),
            ),
        ));
    };
    Ok(Json(json!({"ok":true,"data":data})))
}

pub(super) async fn search_documents(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let titles_only = headers
        .get("x-hyperidle-document-view")
        .is_some_and(|v| v == "titles");
    let input = action_input(headers, body, &actor, |v| {
        crate::document_input::parse(v).map_err(validation)
    })?;
    let problems = crate::document_input::problems(&input);
    if !problems.is_empty() {
        return Err(refused(problems));
    }
    let data = if let Some(session) = input.get("forSession") {
        let mut db = ws.inbox.db.write().await;
        let tx = db
            .build_transaction()
            .isolation_level(tokio_postgres::IsolationLevel::ReadCommitted)
            .start()
            .await
            .map_err(crate::internal)?;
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
        crate::document_rows::search(&*ws.inbox.db.read().await, &actor, &input, titles_only)
            .await
            .map_err(crate::internal)?
    };
    Ok(Json(json!({"ok":true,"data":data})))
}

pub(super) async fn open_document(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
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
    Ok(Json(json!({"ok":true,"data":data})))
}

fn refused(problems: Vec<Value>) -> Failure {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        Json(json!({"ok":false,"problems":problems})),
    )
}

fn include_history(headers: &HeaderMap) -> bool {
    !headers
        .get("x-hyperidle-thread-view")
        .is_some_and(|v| v == "metadata")
}

pub(super) async fn adjust_thread(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let history = include_history(&headers);
    let key = receipts::key(&headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::adjust::parse(v).map_err(validation)
    })?;
    let problems = crate::adjust::problems(&input);
    if !problems.is_empty() {
        return Err(refused(problems));
    }
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let receipt = Receipt::new(key, "adjust_thread", &input);
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        return Ok(Json(json!({"ok":true,"data":data})));
    }
    let saved = match crate::adjust::write(&tx, &actor, &input, &now(), history).await {
        Ok(saved) => saved,
        Err(e) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(match e {
                crate::changes::Error::Problems(p) => refused(p),
                crate::changes::Error::Unavailable => server_error(),
            });
        }
    };
    receipt.keep(&tx, &actor, &saved.view).await?;
    tx.commit().await.map_err(crate::internal)?;
    drop(db);
    for event in saved.events {
        event.publish(&ws.inbox)
    }
    Ok(Json(json!({"ok":true,"data":saved.view})))
}

fn run_header(headers: &HeaderMap) -> Value {
    let mut runs = headers.get_all("x-hyperidle-run").iter();
    let Some(raw) = runs
        .next()
        .filter(|_| runs.next().is_none())
        .and_then(|h| serde_json::from_slice::<Value>(h.as_bytes()).ok())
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
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let mut huddles = headers.get_all("x-hyperidle-huddle").iter();
    let huddle = huddles.next().map(|first| {
        first
            .to_str()
            .ok()
            .filter(|id| !id.is_empty() && huddles.next().is_none())
            .map(str::to_owned)
    });
    let run = run_header(&headers);
    let input = action_input(headers, body, &actor, |v| {
        crate::send_input::parse(v).map_err(validation)
    })?;
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let saved = match crate::send::write(&tx, &actor, &input, &run, &now()).await {
        Ok(saved) => saved,
        Err(e) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(match e {
                crate::changes::Error::Problems(p) => refused(p),
                crate::changes::Error::Unavailable => server_error(),
            });
        }
    };
    // A final utterance may arrive after Leave, or during a different call.
    if let Some(expected) = huddle {
        let allowed = match expected.as_deref() {
            Some(id) if saved.data["message"]["payload"]["huddle"] == id => {
                crate::live::speaking(&tx, id, &actor)
                    .await
                    .map_err(crate::internal)?
            }
            _ => false,
        };
        if !allowed {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(refused(vec![
                json!({"code":"huddle_ended","message":"You are no longer in this huddle."}),
            ]));
        }
    }
    tx.commit().await.map_err(crate::internal)?;
    drop(db);
    for event in saved.changes {
        event.publish(&ws.inbox)
    }
    for (user, id) in saved.nudges {
        ws.inbox.inserted(user, id)
    }
    Ok(Json(json!({"ok":true,"data":saved.data})))
}

pub(super) async fn edit_document(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let run = run_header(&headers);
    let key = receipts::key(&headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::document_input::edit(v).map_err(validation)
    })?;
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let receipt = Receipt::new(key, "edit_document", &input);
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        return Ok(Json(json!({"ok":true,"data":data})));
    }
    let saved = match crate::document_edit::write(&tx, &actor, &input, &run, &now()).await {
        Ok(saved) => saved,
        Err(err) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(match err {
                crate::changes::Error::Problems(p) => refused(p),
                crate::changes::Error::Unavailable => server_error(),
            });
        }
    };
    receipt.keep(&tx, &actor, &saved.view).await?;
    tx.commit().await.map_err(crate::internal)?;
    drop(db);
    for event in saved.events {
        event.publish(&ws.inbox)
    }
    Ok(Json(json!({"ok":true,"data":saved.view})))
}

pub(super) async fn open_thread(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    conversations(ws, actor, headers, body, true).await
}

pub(super) async fn search_threads(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    conversations(ws, actor, headers, body, false).await
}

async fn conversations(
    ws: Workspace,
    actor: String,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
    open: bool,
) -> Result<Json<Value>, Failure> {
    let history = include_history(&headers);
    let parse = if open {
        crate::input::by_id
    } else {
        crate::conversations::parse
    };
    let input = action_input(headers, body, &actor, |v| parse(v).map_err(validation))?;
    let mut db = ws.inbox.db.write().await;
    let tx = db
        .build_transaction()
        .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()
        .await
        .map_err(crate::internal)?;
    let data = crate::conversations::search(&tx, &actor, &input, open, history).await;
    tx.rollback().await.map_err(crate::internal)?;
    drop(db);
    let Some(data) = data.map_err(crate::internal)? else {
        return Err(refused(vec![json!({
            "code": "not_found",
            "message": format!("Thread {} not found", input["id"].as_str().unwrap())
        })]));
    };
    Ok(Json(json!({"ok":true,"data":data})))
}

pub(super) async fn edit_task(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let key = receipts::key(&headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::task_input::parse(v).map_err(validation)
    })?;
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let receipt = Receipt::new(key, "edit_task", &input);
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        return Ok(Json(json!({"ok":true,"data":data})));
    }
    let saved = match crate::task_edit::write(&tx, &actor, &input, &now()).await {
        Ok(saved) => saved,
        Err(e) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(match e {
                crate::changes::Error::Problems(p) => refused(p),
                crate::changes::Error::Unavailable => server_error(),
            });
        }
    };
    receipt.keep(&tx, &actor, &saved.saved.view).await?;
    tx.commit().await.map_err(crate::internal)?;
    drop(db);
    for event in saved.saved.events {
        event.publish(&ws.inbox)
    }
    for (agent, id) in saved.nudges {
        ws.inbox.inserted(agent, id)
    }
    Ok(Json(json!({"ok":true,"data":saved.saved.view})))
}

pub(super) async fn edit_workflow(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let key = receipts::key(&headers)?;
    let input = action_input(headers, body, &actor, |v| {
        crate::workflow_input::parse(v).map_err(validation)
    })?;
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    let receipt = Receipt::new(key, "edit_workflow", &input);
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        return Ok(Json(json!({"ok":true,"data":data})));
    }
    let failure = |error| match error {
        crate::changes::Error::Problems(p) => refused(p),
        crate::changes::Error::Unavailable => server_error(),
    };
    let (views, effects) =
        crate::workflow_edit::write(&tx, &actor, &input, time::OffsetDateTime::now_utc())
            .await
            .map_err(failure)?;
    let views = views.map(Value::Array);
    if let Ok(views) = &views {
        receipt.keep(&tx, &actor, views).await?;
    }
    // What was saved before a refused item stays, with its live updates.
    tx.commit().await.map_err(crate::internal)?;
    drop(db);
    effects.publish(&ws.inbox);
    Ok(Json(json!({"ok":true,"data":views.map_err(failure)?})))
}

pub(super) async fn search_plugins(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    bundles: Option<Extension<BundledPlugins>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let input = action_input(headers, body, &actor, |v| {
        plugins::parse(v).map_err(validation)
    })?;
    let db = ws.inbox.db.read().await;
    let rows = plugins::installed(&*db, &actor)
        .await
        .map_err(crate::internal)?;
    let teams = db
        .query("SELECT team_id FROM user_teams WHERE user_id=$1", &[&actor])
        .await
        .map_err(crate::internal)?
        .into_iter()
        .map(|row| row.try_get::<_, String>(0))
        .collect::<Result<Vec<_>, _>>()
        .map_err(crate::internal)?;
    drop(db);
    let data = tokio::task::spawn_blocking(move || {
        plugins::list(rows, &input, &teams, bundles.map(|Extension(b)| b))
    })
    .await
    .map_err(crate::internal)?;
    Ok(Json(json!({"ok":true,"data":data})))
}

pub(super) async fn edit_plugin(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    bundles: Option<Extension<BundledPlugins>>,
    storage: Option<Extension<PluginStorage>>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Json<Value>, Failure> {
    let key = receipts::key(&headers)?;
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
    let receipt = Receipt::new(key, "edit_plugin", &input);
    // An answered install does not need its source again.
    let mut db = ws.inbox.db.write().await;
    let tx = db.transaction().await.map_err(crate::internal)?;
    if let Some(data) = receipt.seen(&tx, &actor).await? {
        drop(tx);
        drop(db);
        return installed(data, || {}).await;
    }
    drop(tx);
    drop(db);
    let snapshot = if let Some(source) = input.get("source") {
        if source["kind"] != "bundled" && storage.as_ref().is_some_and(|s| s.0.shared) {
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
        let Extension(config) =
            storage.ok_or_else(|| failed("Plugin storage is not configured.".into()))?;
        let source = source.clone();
        Some(
            tokio::task::spawn_blocking(move || {
                plugin_files::stage(config, source, bundles.map(|b| b.0))
            })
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
        return installed(data, || {}).await;
    }
    let (saved, prior) = match plugin_edit::write(&tx, &actor, &input, snapshot.as_ref()).await {
        Ok(s) => s,
        Err(e) => {
            tx.rollback().await.map_err(crate::internal)?;
            return Err(match e {
                changes::Error::Problems(p) => refused(p),
                changes::Error::Unavailable => server_error(),
            });
        }
    };
    let retire = match (snapshot.as_ref(), prior) {
        (Some(_), Some(old)) => match tx
            .query_opt(
                "SELECT 1 FROM plugins WHERE install_path=$1 LIMIT 1",
                &[&old],
            )
            .await
        {
            Ok(None) => Some(old),
            Ok(Some(_)) => None,
            Err(error) => {
                let _ = tx.rollback().await;
                return Err(crate::internal(error));
            }
        },
        _ => None,
    };
    // If COMMIT loses its reply the database may already reference the snapshot.
    let kept = snapshot.map(|s| s.files.keep());
    receipt.keep(&tx, &actor, &saved.view).await?;
    tx.commit().await.map_err(crate::internal)?;
    drop(db);
    for event in saved.events {
        event.publish(&ws.inbox);
    }
    installed(saved.view, move || {
        if let (Some(current), Some(old)) = (kept, retire) {
            plugin_files::remove_snapshot(&current, &old);
        }
    })
    .await
}

/// Answers with the plugin and whether its source is still there right now.
async fn installed(
    mut view: Value,
    first: impl FnOnce() + Send + 'static,
) -> Result<Json<Value>, Failure> {
    let data = tokio::task::spawn_blocking(move || {
        first();
        plugins::decorate(&mut view);
        view
    })
    .await
    .map_err(crate::internal)?;
    Ok(Json(json!({"ok":true,"data":data})))
}
