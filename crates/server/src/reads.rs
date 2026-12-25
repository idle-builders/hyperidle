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
fn display(row: &Row, actor: &str, preview: bool) -> Result<Value, Error> {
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
    if preview {
        let mut units = 0;
        let end = raw
            .char_indices()
            .find_map(|(i, c)| {
                units += c.len_utf16();
                (units > 2048).then_some(i)
            })
            .unwrap_or(raw.len());
        msg["payload"] = json!({"text":&raw[..end]});
        msg["truncated"] = json!(end < raw.len());
        if let Some(names) = row.try_get::<_, Option<Vec<String>>>("mention_names")?
            && !names.is_empty()
        {
            msg["payload"]["refs"] = Value::Array(
                names
                    .into_iter()
                    .map(|name| json!({"kind":"mention","sourceText":name}))
                    .collect(),
            );
        }
        if row.try_get::<_, bool>("has_change")? {
            msg["hasChange"] = json!(true);
        }
        if row.try_get::<_, bool>("is_app")? {
            msg["payload"]["format"] = json!("html");
        }
        fn valid_anchor_field(s: Option<&str>, max: usize) -> Option<&str> {
            s.filter(|s| {
                !s.trim().is_empty()
                    && !s.chars().any(char::is_control)
                    && s.encode_utf16().count() <= max
            })
        }
        if let Some(decision) = row.try_get::<_, Option<&str>>("decision")? {
            msg["payload"]["decision"] = json!(decision);
            if let Some(target) = valid_anchor_field(row.try_get("review_target")?, 512) {
                msg["payload"]["resolvesMessageId"] = json!(target);
            }
        }
        if let Some(raw) = row.try_get::<_, Option<&str>>("element_anchor")?
            && let Ok(anchor) = serde_json::from_str::<Value>(raw)
            && let Some(id) = valid_anchor_field(anchor["id"].as_str(), 64)
            && let Some(part) = valid_anchor_field(anchor["part"].as_str(), 64)
            && let Some(review) = valid_anchor_field(anchor["review"].as_str(), 512)
            && let Some(label) = valid_anchor_field(anchor["label"].as_str(), 128)
            && let Some(selector) = valid_anchor_field(anchor["spot"]["selector"].as_str(), 512)
        {
            msg["payload"]["anchor"] = json!({"id":id,"part":part,"review":review,"label":label,"spot":{"kind":"element","selector":selector}});
        }
        for (key, column) in [
            ("huddle", "huddle"),
            ("startedAt", "started_at"),
            ("endedAt", "ended_at"),
        ] {
            if let Some(s) = row.try_get::<_, Option<&str>>(column)? {
                msg["payload"][key] = json!(s)
            }
        }
        if kind == "huddle" && row.try_get::<_, bool>("ended_at_null")? {
            msg["payload"]["endedAt"] = Value::Null
        }
    } else {
        let payload =
            serde_json::from_str::<Value>(raw).unwrap_or_else(|_| json!({"text":"Message"}));
        if payload["redacted"] != true {
            msg["payload"] = payload
        }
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
    AnchorMissing,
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
        "SELECT {FIELDS},m.deleted_at,m.payload,md5(m.payload) AS version FROM messages m LEFT JOIN users u ON u.id=m.sender_id WHERE m.thread_id=$1 AND {}",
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
    let mut msg = display(&row, actor, false)?;
    msg["version"] = json!(
        live_request
            .then(|| row.try_get::<_, &str>("version"))
            .transpose()?
    );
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
 ORDER BY m.created_at,m.id LIMIT 1",&[&thread,&kind,&msg["id"].as_str()]).await?;
        if let Some(r) = reply
            && let Ok(p) = serde_json::from_str(r.try_get("payload")?)
            && let Some(summary) = summary(kind, &p)
        {
            data["resolution"] = json!({"authorName":author(&r,actor)?,"summary":summary});
        }
    }
    if live_request && msg["type"]=="plain" && msg["payload"]["change"].is_object()
        && let Some(doc)=tx.query_opt("SELECT d.id,d.version FROM threads t JOIN documents d ON d.id=t.host_id WHERE t.id=$1 AND t.host_kind='document' AND t.deleted_at IS NULL AND d.format='markdown' AND d.status='active'",&[&thread]).await?
        && msg["payload"]["anchor"]["part"]==doc.try_get::<_,&str>(0)? {
        data["documentVersion"]=json!(doc.try_get::<_,i32>(1)?);
    }
    data["message"] = msg;
    Ok(Found(data))
}

struct Cursor {
    at: String,
    id: String,
}
impl Cursor {
    fn read(row: Row) -> Result<Self, Error> {
        Ok(Self {
            at: row.try_get(0)?,
            id: row.try_get(1)?,
        })
    }
    fn json(&self) -> Value {
        json!({"createdAt":self.at,"id":self.id})
    }
}
async fn page(
    tx: &Transaction<'_>,
    thread: &str,
    after: bool,
    limit: usize,
    cursor: Option<&Cursor>,
) -> Result<Vec<Cursor>, Error> {
    let (dir, cmp) = if after { ("ASC", ">") } else { ("DESC", "<") };
    let bound = if cursor.is_some() {
        format!("AND (created_at,id) {cmp} ($3,$4)")
    } else {
        String::new()
    };
    let sql = format!(
        "SELECT created_at,id FROM messages WHERE thread_id=$1 AND deleted_at IS NULL {bound} ORDER BY created_at {dir},id {dir} LIMIT $2"
    );
    let limit = limit as i64;
    let rows = if let Some(c) = cursor {
        tx.query(&sql, &[&thread, &limit, &c.at, &c.id]).await?
    } else {
        tx.query(&sql, &[&thread, &limit]).await?
    };
    rows.into_iter().map(Cursor::read).collect()
}
async fn window(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
    input: &Value,
) -> Result<ResultBody, Error> {
    let limit = input["limit"].as_f64().unwrap_or(40.) as usize;
    let cursors = if let Some(around) = input["around"].as_str() {
        let Some(row)=tx.query_opt("SELECT created_at,id FROM messages WHERE thread_id=$1 AND id=$2 AND deleted_at IS NULL",&[&id,&around]).await? else{return Ok(AnchorMissing)};
        let anchor = Cursor::read(row)?;
        let earlier = page(tx, id, false, limit - 1, Some(&anchor)).await?;
        let later = page(tx, id, true, limit - 1, Some(&anchor)).await?;
        let n = earlier.len().min((limit / 2).max(limit - 1 - later.len()));
        later
            .into_iter()
            .take(limit - 1 - n)
            .rev()
            .chain([anchor])
            .chain(earlier.into_iter().take(n))
            .collect()
    } else {
        let after = input.get("after").is_some();
        let c = input
            .get("after")
            .or_else(|| input.get("before"))
            .map(|v| Cursor {
                at: v["createdAt"].as_str().unwrap().into(),
                id: v["id"].as_str().unwrap().into(),
            });
        let mut p = page(tx, id, after, limit, c.as_ref()).await?;
        if after {
            p.reverse()
        }
        p
    };
    let head = page(tx, id, false, 1, None).await?.pop().map(|c| c.id);
    let tail = page(tx, id, true, 1, None).await?.pop().map(|c| c.id);
    let newer = cursors
        .first()
        .filter(|c| Some(&c.id) != head.as_ref())
        .map(Cursor::json);
    let older = cursors
        .last()
        .filter(|c| Some(&c.id) != tail.as_ref())
        .map(Cursor::json);
    let ids: Vec<_> = cursors.iter().map(|c| c.id.as_str()).collect();
    let sql = format!(
        "SELECT {FIELDS},{} FROM messages m LEFT JOIN users u ON u.id=m.sender_id WHERE m.id=ANY($1) AND m.thread_id=$2 ORDER BY m.created_at DESC,m.id DESC",
        crate::preview::COLUMNS
    );
    let rows = tx
        .query(&sql, &[&ids, &id])
        .await?
        .iter()
        .map(|r| display(r, actor, true))
        .collect::<Result<Vec<_>, _>>()?;
    let title = crate::thread_titles::titles(tx, actor, &[id.to_owned()])
        .await?
        .remove(id)
        .unwrap_or_else(|| "Untitled conversation".into());
    Ok(Found(
        json!({"thread":{"id":id,"computedTitle":title},"rows":rows,"older":older,"newer":newer,"headMessageId":head}),
    ))
}
pub async fn read(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    single: bool,
) -> Result<ResultBody, Error> {
    let id = input[if single { "threadId" } else { "id" }]
        .as_str()
        .unwrap();
    if !crate::visibility::threads(tx, actor, &[id.to_owned()])
        .await?
        .contains(id)
    {
        return Ok(Missing);
    }
    if single {
        detail(tx, actor, id, input).await
    } else {
        window(tx, actor, id, input).await
    }
}
