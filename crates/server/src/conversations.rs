use crate::input::{Field, Rule, validate};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tokio_postgres::{Error, Transaction};

pub const HOST: Rule = Rule::Object(
    &[
        Field(
            "kind",
            Rule::Enum(&["document", "agent", "user", "team", "factory"]),
            true,
        ),
        Field("id", Rule::Nonempty, true),
    ],
    false,
);
pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    use Rule::*;
    const SEARCH: Rule = Object(
        &[
            Field("mine", Boolean, false),
            Field("member", Nonempty, false),
            Field("host", HOST, false),
            Field("text", Nonempty, false),
            Field("ids", Array(&String, false), false),
            Field(
                "limit",
                Integer {
                    min: 1,
                    max: Some(50),
                },
                false,
            ),
        ],
        true,
    );
    let mut issues = vec![];
    validate(SEARCH, Some(&input), &mut vec![], &mut issues);
    if issues.is_empty() {
        Ok(input)
    } else {
        Err(issues)
    }
}

fn matches_text(row: &Value, needle: &str) -> bool {
    let text = row["text"].as_str();
    if row["html"] == true && text.is_some_and(|s| !s.is_empty()) {
        let html = text.unwrap();
        [crate::app_page::summary(html), crate::app_page::title(html)]
            .into_iter()
            .flatten()
            .any(|s| s.to_lowercase().contains(needle))
    } else {
        [text, row["subtitle"].as_str()]
            .into_iter()
            .flatten()
            .any(|s| s.to_lowercase().contains(needle))
    }
}

async fn hits(
    tx: &Transaction<'_>,
    actor: &str,
    query: &str,
    limit: usize,
) -> Result<HashMap<String, Value>, Error> {
    let mut found = HashMap::new();
    let mut cursor = None;
    let needle = query.to_lowercase();
    // Candidates for a thread are contiguous. Keep a title hit provisional until all its app metadata has been checked.
    let mut pending: Option<String> = None;
    loop {
        let batch = crate::conversation_hits::candidates(tx, actor, query, cursor.as_ref()).await?;
        let ids: Vec<_> = batch
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect();
        let visible = crate::visibility::threads(tx, actor, &ids).await?;
        for (row, id) in batch.iter().zip(&ids) {
            if pending.as_ref().is_some_and(|p| p != id) {
                found.insert(pending.take().unwrap(), Value::Null);
                if found.len() == limit {
                    return Ok(found);
                }
            }
            if !visible.contains(id) || found.contains_key(id) {
                continue;
            }
            if matches_text(row, &needle) {
                pending = None;
                found.insert(id.clone(), row["messageId"].clone());
                if found.len() == limit {
                    return Ok(found);
                }
            } else if row["titleMatch"] == true {
                if row["messageId"].is_null() {
                    found.insert(id.clone(), Value::Null);
                    if found.len() == limit {
                        return Ok(found);
                    }
                } else {
                    pending = Some(id.clone());
                }
            }
        }
        if batch.len() < 50 {
            break;
        }
        let mut last = batch.into_iter().last().unwrap();
        let id = ids.last().unwrap();
        if !visible.contains(id) || found.contains_key(id) {
            last["messageId"] = Value::Null
        }
        cursor = Some(last);
    }
    if let Some(id) = pending
        && found.len() < limit
    {
        found.insert(id, Value::Null);
    }
    Ok(found)
}

pub(crate) fn participants(raw: &str) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(raw)
        .ok()
        .filter(|v| v.iter().all(|s| !s.is_empty()))
        .unwrap_or_default()
}

pub async fn search(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    open: bool,
    include_messages: bool,
) -> Result<Option<Value>, Error> {
    let viewer = input["member"].as_str().unwrap_or(actor);
    let mut matched = HashMap::new();
    let mut member = None;
    let mut host = None;
    let mut ids = None;
    let mut limit = input["limit"].as_f64().map(|v| v as usize);
    if open {
        ids = Some(vec![input["id"].as_str().unwrap().to_owned()]);
    } else if let Some(list) = input["ids"].as_array() {
        ids = Some(
            list.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        );
        limit = None;
    } else if let Some(kind) = input["host"]["kind"].as_str() {
        host = Some(kind);
        limit = None;
    } else if let Some(text) = input["text"].as_str() {
        matched = hits(tx, actor, text, limit.unwrap_or(50)).await?;
        ids = Some(matched.keys().cloned().collect());
    } else if input.get("member").is_some() || input["mine"] != false {
        member = Some(viewer)
    } else {
        return Ok(Some(json!([])));
    }
    if ids.as_ref().is_some_and(Vec::is_empty) {
        return Ok((!open).then(|| json!([])));
    }
    let rows = tx
        .query(
            &format!(
                "SELECT id,participants,{PROJECTION}::text AS data
 FROM threads WHERE deleted_at IS NULL AND ($1::text[] IS NULL OR id=ANY($1))
 AND ($2::text IS NULL OR (host_kind=$2 AND host_id=$3))
 AND ($4::text IS NULL OR strpos(participants,$4)>0)
 ORDER BY last_active_at DESC,id DESC"
            ),
            &[
                &ids,
                &host,
                &input["host"]["id"].as_str(),
                &member.map(|m| json!(m).to_string()),
            ],
        )
        .await?;
    let mut threads = vec![];
    for row in rows {
        let members = participants(row.try_get("participants")?);
        if member.is_some_and(|m| !members.iter().any(|s| s == m)) {
            continue;
        }
        let mut thread: Value = serde_json::from_str(row.try_get("data")?).expect("Postgres JSON");
        thread["members"] = json!(members);
        threads.push(thread);
    }
    let ids = |rows: &[Value]| {
        rows.iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let visible = crate::visibility::threads(tx, actor, &ids(&threads)).await?;
    threads.retain(|t| visible.contains(t["id"].as_str().unwrap()));
    if let Some(n) = limit {
        threads.truncate(n)
    }
    if threads.is_empty() {
        return Ok((!open).then(|| json!([])));
    }
    let keys = ids(&threads);
    let titles = crate::thread_titles::titles(tx, actor, &keys).await?;
    let cards = active(tx, &keys).await?;
    for (thread, id) in threads.iter_mut().zip(&keys) {
        thread["computedTitle"] = json!(
            titles
                .get(id)
                .map(String::as_str)
                .unwrap_or("Untitled conversation")
        );
    }
    if open {
        return detail(tx, threads.remove(0), &cards, include_messages)
            .await
            .map(Some);
    }
    let mut last = HashMap::new();
    for row in tx.query("SELECT DISTINCT ON(thread_id) thread_id,sender_id,payload,redacted_at FROM messages WHERE thread_id=ANY($1) AND deleted_at IS NULL ORDER BY thread_id,created_at DESC,id DESC",&[&keys]).await?{
 last.insert(row.try_get::<_,String>(0)?,row);
 }
    for (thread, id) in threads.iter_mut().zip(&keys) {
        let mut sender = None;
        let mut preview = None;
        let mut mentions = false;
        if let Some(r) = last.get(id) {
            sender = Some(r.try_get::<_, &str>("sender_id")?);
            if r.try_get::<_, Option<&str>>("redacted_at")?.is_none() {
                let raw = r.try_get::<_, &str>("payload")?;
                (preview, mentions) = crate::app_page::preview(raw, actor);
            }
        }
        thread["lastSenderId"] = json!(sender);
        thread["lastMessagePreview"] = json!(preview);
        thread["mentionsYou"] = json!(mentions && sender != Some(actor));
        thread["matchedMessageId"] = json!(matched.get(id));
        thread["need"] = need(cards.get(id).map(Vec::as_slice).unwrap_or_default(), viewer);
    }
    Ok(Some(Value::Array(threads)))
}

struct Card {
    id: String,
    kind: String,
    sender: String,
    agent: bool,
    reviewer: Option<String>,
}
fn need(cards: &[Card], viewer: &str) -> Value {
    use hyperidle_domain::needs::{Need, ThreadMessage, compute_thread_need};
    let msgs: Vec<_> = cards
        .iter()
        .map(|c| ThreadMessage {
            kind: &c.kind,
            sender_id: &c.sender,
            sender_is_agent: c.agent,
            reviewer: c.reviewer.as_deref(),
        })
        .collect();
    json!(compute_thread_need(viewer, &msgs).map(|v| match v {
        Need::Stuck => "stuck",
        Need::Input => "input",
        Need::Review => "review",
    }))
}

// A resolved successor can supersede an open review, even without an explicit link.
async fn active(tx: &Transaction<'_>, ids: &[String]) -> Result<HashMap<String, Vec<Card>>, Error> {
    struct Ask {
        id: String,
        kind: String,
        sender: String,
        created_at: String,
        resolved: bool,
        agent: bool,
        task: Option<String>,
        previous: Option<String>,
        reviewer: Option<String>,
    }
    let rows = tx
        .query(
            "WITH asks AS (
                 SELECT m.id, m.type, m.thread_id, m.sender_id, m.created_at,
                        m.resolved_at IS NOT NULL AS resolved,
                        coalesce(u.kind = 'ai', false) AS agent,
                        CASE WHEN pg_input_is_valid(m.payload, 'jsonb') THEN m.payload::jsonb END AS p,
                        m.payload
                 FROM messages m LEFT JOIN users u ON u.id = m.sender_id
                 WHERE m.thread_id = ANY($1) AND m.type IN ('review', 'questionnaire')
                   AND m.deleted_at IS NULL AND m.redacted_at IS NULL
             )
             SELECT id, type, thread_id, sender_id, created_at, resolved, agent,
                    CASE WHEN p IS NOT NULL AND jsonb_typeof(p->'taskId') = 'string' THEN p->>'taskId' END,
                    CASE WHEN p IS NOT NULL AND type = 'review' AND jsonb_typeof(p->'previousReviewId') = 'string' THEN p->>'previousReviewId' END,
                    CASE WHEN p IS NOT NULL AND type = 'review' AND jsonb_typeof(p->'reviewer') = 'string' THEN nullif(p->>'reviewer', '') END,
                    CASE WHEN p IS NULL THEN payload END
             FROM asks
             WHERE p IS NULL OR p->'redacted' IS DISTINCT FROM 'true'::jsonb
             ORDER BY created_at DESC, id DESC",
            &[&ids],
        )
        .await?;

    let mut by_thread: HashMap<String, Vec<Ask>> = HashMap::new();
    for row in rows {
        let kind: String = row.try_get(1)?;
        let mut task: Option<String> = row.try_get(7)?;
        let mut previous: Option<String> = row.try_get(8)?;
        let mut reviewer: Option<String> = row.try_get(9)?;
        if let Some(raw) = row.try_get::<_, Option<&str>>(10)?
            && let Ok(p) = serde_json::from_str::<Value>(raw)
        {
            if p["redacted"] == true {
                continue;
            }
            task = p["taskId"].as_str().map(str::to_owned);
            if kind == "review" {
                previous = p["previousReviewId"].as_str().map(str::to_owned);
                reviewer = p["reviewer"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
            }
        }
        by_thread
            .entry(row.try_get::<_, String>(2)?)
            .or_default()
            .push(Ask {
                id: row.try_get(0)?,
                kind,
                sender: row.try_get(3)?,
                created_at: row.try_get(4)?,
                resolved: row.try_get(5)?,
                agent: row.try_get(6)?,
                task,
                previous,
                reviewer,
            });
    }

    let mut active = HashMap::new();
    for (thread, asks) in by_thread {
        let superseded: HashSet<&str> = asks
            .iter()
            .filter(|a| a.kind == "review")
            .filter_map(|a| a.previous.as_deref())
            .collect();
        let mut latest_resolved: HashMap<(&str, Option<&str>), &str> = HashMap::new();
        for ask in asks.iter().filter(|a| a.kind == "review" && a.resolved) {
            let key = (ask.sender.as_str(), ask.task.as_deref());
            latest_resolved
                .entry(key)
                .and_modify(|at| {
                    if ask.created_at.as_str() > *at {
                        *at = ask.created_at.as_str();
                    }
                })
                .or_insert(ask.created_at.as_str());
        }
        let cards: Vec<Card> = asks
            .iter()
            .filter(|a| !a.resolved)
            .filter(|a| {
                a.kind != "review"
                    || (!superseded.contains(a.id.as_str())
                        && latest_resolved
                            .get(&(a.sender.as_str(), a.task.as_deref()))
                            .is_none_or(|&at| at <= a.created_at.as_str()))
            })
            .map(|a| Card {
                id: a.id.clone(),
                kind: a.kind.clone(),
                sender: a.sender.clone(),
                agent: a.agent,
                reviewer: a.reviewer.clone(),
            })
            .collect();
        if !cards.is_empty() {
            active.insert(thread, cards);
        }
    }
    Ok(active)
}

async fn detail(
    tx: &Transaction<'_>,
    thread: Value,
    cards: &HashMap<String, Vec<Card>>,
    include_messages: bool,
) -> Result<Value, Error> {
    let id = thread["id"].as_str().unwrap();
    let ids: Vec<_> = thread["members"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let mut members = vec![];
    for row in tx.query("SELECT u.id,u.name,u.discipline,u.kind='ai' FROM unnest($1::text[]) WITH ORDINALITY AS m(id,n) JOIN users u ON u.id=m.id ORDER BY n",&[&ids]).await?{
 members.push(json!({"id":row.try_get::<_,&str>(0)?,"name":row.try_get::<_,&str>(1)?,"discipline":row.try_get::<_,Option<&str>>(2)?,"isAgent":row.try_get::<_,bool>(3)?}));
 }
    let host_title = if thread["hostKind"] == "document" {
        tx.query_opt(
            "SELECT title FROM documents WHERE id=$1",
            &[&thread["hostId"].as_str()],
        )
        .await?
        .map(|r| r.try_get::<_, String>(0))
        .transpose()?
    } else {
        None
    };
    let head = cards.get(id).and_then(|v| v.first()).map(|c| &c.id);
    let mut view =
        json!({"thread":thread,"members":members,"headMessageId":head,"hostTitle":host_title});
    if include_messages {
        view["messages"] = Value::Array(history(tx, id).await?);
    }
    Ok(view)
}

async fn history(tx: &Transaction<'_>, id: &str) -> Result<Vec<Value>, Error> {
    let mut messages = vec![];
    for row in tx.query("SELECT id,sender_id,type,client_key,resolved_at,deleted_at,redacted_at,created_at,payload,md5(payload) FROM messages WHERE thread_id=$1 ORDER BY created_at DESC,id DESC",&[&id]).await?{
 let redacted=row.try_get::<_,Option<&str>>(6)?;
 let mut payload:Value=serde_json::from_str(row.try_get(8)?).unwrap_or(Value::Null);
 let mut version=Some(row.try_get::<_,&str>(9)?);
 if redacted.is_some()||payload["redacted"]==true{payload=json!({"redacted":true});version=None}
 messages.push(json!({"id":row.try_get::<_,&str>(0)?,"threadId":id,"senderId":row.try_get::<_,&str>(1)?,"type":row.try_get::<_,&str>(2)?,"clientKey":row.try_get::<_,&str>(3)?,"resolvedAt":row.try_get::<_,Option<&str>>(4)?,"deletedAt":row.try_get::<_,Option<&str>>(5)?,"redactedAt":redacted,"createdAt":row.try_get::<_,&str>(7)?,"version":version,"payload":payload}));
 }
    Ok(messages)
}

const PROJECTION: &str = "json_build_object('id',id,'hostKind',host_kind,'hostId',host_id,'initiatorId',initiator_id,'title',title,'pinned',pinned,'position',position,'resolvedAt',resolved_at,'deletedAt',deleted_at,'lastActiveAt',last_active_at,'createdAt',created_at)";

/// Authorized by the writer under the thread lock. A delete or leave still returns the resulting view.
pub(crate) async fn after_write(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
    include_messages: bool,
) -> Result<Value, Error> {
    let thread = thread_after_write(tx, actor, id).await?;
    detail(
        tx,
        thread,
        &active(tx, &[id.to_owned()]).await?,
        include_messages,
    )
    .await
}
pub(crate) async fn has_active(tx: &Transaction<'_>, id: &str) -> Result<bool, Error> {
    Ok(active(tx, &[id.to_owned()])
        .await?
        .get(id)
        .is_some_and(|v| !v.is_empty()))
}
pub(crate) async fn thread_after_write(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
) -> Result<Value, Error> {
    let row = tx
        .query_one(
            &format!("SELECT participants,{PROJECTION}::text FROM threads WHERE id=$1"),
            &[&id],
        )
        .await?;
    let mut thread: Value = serde_json::from_str(row.try_get(1)?).expect("Postgres JSON");
    thread["members"] = json!(participants(row.try_get(0)?));
    let keys = [id.to_owned()];
    let titles = crate::thread_titles::titles(tx, actor, &keys).await?;
    thread["computedTitle"] = json!(
        titles
            .get(id)
            .map(String::as_str)
            .unwrap_or("Untitled conversation")
    );
    Ok(thread)
}
