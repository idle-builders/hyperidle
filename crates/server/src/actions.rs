use super::*;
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
fn malformed_json() -> Failure {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":"Malformed JSON in request body","code":"VALIDATION_ERROR"})),
    )
}
fn is_json_content_type(headers: &HeaderMap) -> bool {
    let Some(raw) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    else {
        return false;
    };
    let media = raw.split(';').next().unwrap_or("").trim();
    let Some((ty, sub)) = media.split_once('/') else {
        return false;
    };
    ty.eq_ignore_ascii_case("application")
        && (sub.eq_ignore_ascii_case("json")
            || sub
                .rsplit_once('+')
                .is_some_and(|(p, s)| !p.is_empty() && s.eq_ignore_ascii_case("json")))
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
    let keys: Vec<_> = map
        .keys()
        .filter(|k| !matches!(k.as_str(), "ids" | "teamIds" | "agentId"))
        .collect();
    if !keys.is_empty() {
        let plural = if keys.len() > 1 { "s" } else { "" };
        let names = keys
            .iter()
            .map(|k| serde_json::to_string(k).unwrap())
            .collect::<Vec<_>>()
            .join(", ");
        issues.push(json!({"code":"unrecognized_keys","keys":keys,"path":[],"message":format!("Unrecognized key{plural}: {names}")}));
    }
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
    let value = if is_json_content_type(&headers) {
        let bytes = body.map_err(|e| {
            if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
                (
                    StatusCode::PAYLOAD_TOO_LARGE,
                    Json(json!({"error":"Request body too large","code":"PAYLOAD_TOO_LARGE"})),
                )
            } else {
                malformed_json()
            }
        })?;
        serde_json::from_slice(&bytes).map_err(|_| malformed_json())?
    } else {
        json!({})
    };
    let search = parse_search(value)?;
    if actor.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            Json(
                json!({"ok":false,"problems":[{"code":"no_person","message":"This key belongs to no one yet. Start HyperIdle or join a team first."}]}),
            ),
        ));
    }
    let rows = crate::workflows::search(&ws.inbox.db, &actor, search)
        .await
        .map_err(|_| unavailable())?;
    Ok(Json(json!({"ok":true,"data":rows})))
}
