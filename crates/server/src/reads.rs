use serde_json::{Value, json};
use tokio_postgres::{Error, Row, Transaction};

const FIELDS: &str = "m.id,m.thread_id,m.sender_id,m.type,m.client_key,m.resolved_at,m.redacted_at,m.created_at,u.name,u.owner_user_id";
fn author(r: &Row, actor: &str) -> Result<String, Error> {
    let name: Option<String> = r.try_get("name")?;
    if let Some(name) = name.filter(|n| !n.trim().is_empty()) {
        return Ok(name);
    }
    Ok(
        if r.try_get::<_, &str>("sender_id")? == "system:propagation" {
            "HyperIdle"
        } else if r.try_get::<_, Option<&str>>("owner_user_id")? == Some(actor) {
            "Assistant"
        } else {
            "Unknown participant"
        }
        .to_owned(),
    )
}
fn display(row: &Row, actor: &str) -> Result<Value, Error> {
    let sender: &str = row.try_get("sender_id")?;
    let kind: &str = row.try_get("type")?;
    let redacted: Option<&str> = row.try_get("redacted_at")?;
    let mut msg = json!({"id":row.try_get::<_,&str>("id")?,"threadId":row.try_get::<_,&str>("thread_id")?,
 "senderId":sender,"type":kind,"resolvedAt":row.try_get::<_,Option<&str>>("resolved_at")?,
 "redactedAt":redacted,"createdAt":row.try_get::<_,&str>("created_at")?,"authorName":author(row,actor)?,
 "payload":{"redacted":true},"truncated":false});
    if sender == actor {
        msg["clientKey"] = json!(row.try_get::<_, &str>("client_key")?)
    }
    let Some(raw) = row
        .try_get::<_, Option<&str>>("payload")?
        .filter(|_| redacted.is_none())
    else {
        return Ok(msg);
    };
    let payload = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| json!({"text":"Message"}));
    if payload["redacted"] != true {
        msg["payload"] = payload
    }
    Ok(msg)
}

fn summary(kind: &str, p: &Value) -> Option<String> {
    let text = |key: &str| p[key].as_str().filter(|v| !v.trim().is_empty());
    match (kind, text("decision")) {
        ("answer", _) => Some(format!(
            "Answered: {}",
            text("option").or_else(|| text("text"))?
        )),
        ("verdict", Some("approve")) => Some("Approved".into()),
        ("verdict", Some("reject")) => {
            Some(text("note").map_or_else(|| "Rejected".into(), |n| format!("Rejected: {n}")))
        }
        _ => None,
    }
}

pub enum ResultBody {
    Found(Value),
    Missing,
}
use ResultBody::*;
async fn detail(
    tx: &Transaction<'_>,
    actor: &str,
    thread: &str,
    input: &Value,
) -> Result<ResultBody, Error> {
    let by_key = input.get("clientKey").is_some();
    let sql = format!(
        "SELECT {FIELDS},m.deleted_at,m.payload FROM messages m LEFT JOIN users u ON u.id=m.sender_id WHERE m.thread_id=$1 AND {}",
        if by_key {
            "m.client_key=$2 AND m.sender_id=$3"
        } else {
            "m.id=$2"
        }
    );
    let row = if by_key {
        tx.query_opt(&sql, &[&thread, &input["clientKey"].as_str(), &actor])
            .await?
    } else {
        tx.query_opt(&sql, &[&thread, &input["messageId"].as_str()])
            .await?
    };
    let Some(row) = row else {
        return Ok(if by_key {
            Found(json!({"message":null}))
        } else {
            Missing
        });
    };
    if row.try_get::<_, Option<&str>>("deleted_at")?.is_some() {
        return Ok(Missing);
    }
    let live_request = row.try_get::<_, Option<&str>>("redacted_at")?.is_none()
        && row
            .try_get::<_, Option<&str>>("payload")?
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .is_some_and(|v| v.is_object() && v["redacted"] != true);
    let msg = display(&row, actor)?;
    let mut data = json!({"message":null});
    let kind = match msg["type"].as_str() {
        Some("questionnaire") => Some("answer"),
        Some("review") => Some("verdict"),
        _ => None,
    };
    if let Some(kind) = kind
        && live_request
        && msg["resolvedAt"].as_str().is_some_and(|s| !s.is_empty())
    {
        let reply=tx.query_opt("SELECT m.sender_id,u.name,u.owner_user_id,m.payload FROM messages m LEFT JOIN users u ON u.id=m.sender_id
 WHERE m.thread_id=$1 AND m.type=$2 AND m.deleted_at IS NULL AND m.redacted_at IS NULL
 AND CASE WHEN pg_input_is_valid(m.payload,'jsonb') THEN m.payload::jsonb->'resolvesMessageId'=to_jsonb($3::text) AND m.payload::jsonb->'redacted' IS DISTINCT FROM 'true'::jsonb ELSE false END
 ORDER BY m.created_at DESC,m.id DESC LIMIT 1",&[&thread,&kind,&msg["id"].as_str()]).await?;
        if let Some(r) = reply
            && let Ok(p) = serde_json::from_str(r.try_get("payload")?)
            && let Some(summary) = summary(kind, &p)
        {
            data["resolution"] = json!({"authorName":author(&r,actor)?,"summary":summary});
        }
    }
    // A proposed change can be applied from its own document's discussion.
    if live_request
        && msg["type"] == "plain"
        && msg["payload"]["change"].is_object()
        && let Some(part) = msg["payload"]["anchor"]["part"].as_str()
        && tx.query_opt("SELECT FROM threads WHERE id=$1 AND host_kind='document' AND host_id=$2 AND deleted_at IS NULL", &[&thread, &part]).await?.is_some()
    {
        data["documentId"] = json!(part);
    }
    data["message"] = msg;
    Ok(Found(data))
}

pub async fn read(tx: &Transaction<'_>, actor: &str, input: &Value) -> Result<ResultBody, Error> {
    let id = input["threadId"].as_str().unwrap();
    if !crate::visibility::threads(tx, actor, &[id.to_owned()])
        .await?
        .contains(id)
    {
        return Ok(Missing);
    }
    detail(tx, actor, id, input).await
}
