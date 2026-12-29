use crate::input::{Field, Rule, validate};
use crate::visibility::{COLUMNS, DOCUMENT};
use hyperidle_domain::app_page;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use tokio_postgres::{Error, Row, Transaction};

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

fn app_shows(row: &Value, needle: &str) -> bool {
    let html = row["text"].as_str().unwrap_or_default();
    [app_page::summary(html), app_page::title(html)]
        .into_iter()
        .flatten()
        .any(|s| s.to_lowercase().contains(needle))
}

/// The threads a search matches: by title, or by what a member wrote in them.
async fn hits(
    tx: &Transaction<'_>,
    actor: &str,
    query: &str,
    limit: usize,
) -> Result<HashSet<String>, Error> {
    let mut found = HashSet::new();
    let mut cursor = None;
    let needle = query.to_lowercase();
    loop {
        let batch = crate::conversation_hits::candidates(tx, actor, query, cursor.as_ref()).await?;
        let ids: Vec<_> = batch
            .iter()
            .filter_map(|r| r["id"].as_str().map(str::to_owned))
            .collect();
        let visible = crate::visibility::threads(tx, actor, &ids).await?;
        for (row, id) in batch.iter().zip(&ids) {
            if !visible.contains(id) || found.contains(id) {
                continue;
            }
            // An app is matched by what it shows, not by its source.
            if row["html"] == true && !app_shows(row, &needle) {
                continue;
            }
            found.insert(id.clone());
            if found.len() == limit {
                return Ok(found);
            }
        }
        if batch.len() < 50 {
            break;
        }
        let mut last = batch.into_iter().last().unwrap();
        let id = ids.last().unwrap();
        if !visible.contains(id) || found.contains(id) {
            last["messageId"] = Value::Null
        }
        cursor = Some(last);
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
) -> Result<Option<Value>, Error> {
    let viewer = input["member"].as_str().unwrap_or(actor);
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
        ids = Some(
            hits(tx, actor, text, limit.unwrap_or(50))
                .await?
                .into_iter()
                .collect(),
        );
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
                "SELECT {COLUMNS},{PROJECTION}::text AS data
 FROM threads t {DOCUMENT} WHERE t.deleted_at IS NULL AND ($2::text[] IS NULL OR t.id=ANY($2))
 AND ($3::text IS NULL OR (t.host_kind=$3 AND t.host_id=$4))
 AND ($5::text IS NULL OR strpos(t.participants,$5)>0)
 ORDER BY t.last_active_at DESC,t.id DESC"
            ),
            &[
                &actor,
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
        if member.is_some_and(|m| !members.iter().any(|s| s == m))
            || !crate::visibility::readable(&row, actor, false)?
        {
            continue;
        }
        let mut thread: Value = serde_json::from_str(row.try_get("data")?).expect("Postgres JSON");
        thread["members"] = json!(members);
        threads.push(thread);
    }
    if let Some(n) = limit {
        threads.truncate(n)
    }
    if threads.is_empty() {
        return Ok((!open).then(|| json!([])));
    }
    crate::thread_titles::add(tx, actor, &mut threads).await?;
    let keys: Vec<_> = threads
        .iter()
        .map(|t| t["id"].as_str().unwrap().to_owned())
        .collect();
    let cards = active(tx, &keys).await?;
    if open {
        return detail(tx, threads.remove(0), &cards).await.map(Some);
    }
    let mut last = HashMap::new();
    // Each conversation's newest, from the end of its index: never a sort of every message.
    for row in tx.query("SELECT m.thread_id,m.sender_id,m.payload FROM unnest($1::text[]) AS t(id) CROSS JOIN LATERAL (SELECT thread_id,sender_id,payload FROM messages WHERE thread_id=t.id AND deleted_at IS NULL ORDER BY created_at DESC,id DESC LIMIT 1) m",&[&keys]).await?{
 last.insert(row.try_get::<_,String>(0)?,row);
 }
    for (thread, id) in threads.iter_mut().zip(&keys) {
        let mut sender = None;
        let mut preview = None;
        let mut mentions = false;
        if let Some(r) = last.get(id) {
            sender = Some(r.try_get::<_, &str>("sender_id")?);
            let raw = r.try_get::<_, &str>("payload")?;
            (preview, mentions) = app_page::preview(raw, actor);
        }
        thread["lastSenderId"] = json!(sender);
        thread["lastMessagePreview"] = json!(preview);
        thread["mentionsYou"] = json!(mentions && sender != Some(actor));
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
                   AND m.deleted_at IS NULL
             )
             SELECT id, type, thread_id, sender_id, created_at, resolved, agent,
                    CASE WHEN p IS NOT NULL AND jsonb_typeof(p->'taskId') = 'string' THEN p->>'taskId' END,
                    CASE WHEN p IS NOT NULL AND type = 'review' AND jsonb_typeof(p->'previousReviewId') = 'string' THEN p->>'previousReviewId' END,
                    CASE WHEN p IS NOT NULL AND type = 'review' AND jsonb_typeof(p->'reviewer') = 'string' THEN nullif(p->>'reviewer', '') END,
                    CASE WHEN p IS NULL THEN payload END
             FROM asks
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
    let messages = Value::Array(history(tx, id).await?);
    Ok(
        json!({"thread":thread,"members":members,"messages":messages,"headMessageId":head,"hostTitle":host_title}),
    )
}

async fn history(tx: &Transaction<'_>, id: &str) -> Result<Vec<Value>, Error> {
    let mut messages = vec![];
    for row in tx
        .query(
            &format!(
                "SELECT {MESSAGE} FROM messages WHERE thread_id=$1 ORDER BY created_at DESC,id DESC"
            ),
            &[&id],
        )
        .await?
    {
        let payload = serde_json::from_str(row.try_get("payload")?).unwrap_or(Value::Null);
        messages.push(message(id, &row, payload)?);
    }
    Ok(messages)
}

pub(crate) const MESSAGE: &str =
    "id,sender_id,type,client_key,resolved_at,deleted_at,redacted_at,created_at,payload";

/// A row of [`MESSAGE`] as callers see it. What a broken payload means is the caller's.
pub(crate) fn message(thread: &str, row: &Row, payload: Value) -> Result<Value, Error> {
    Ok(
        json!({"id":row.try_get::<_,&str>("id")?,"threadId":thread,"senderId":row.try_get::<_,&str>("sender_id")?,"type":row.try_get::<_,&str>("type")?,"clientKey":row.try_get::<_,&str>("client_key")?,"resolvedAt":row.try_get::<_,Option<&str>>("resolved_at")?,"deletedAt":row.try_get::<_,Option<&str>>("deleted_at")?,"redactedAt":row.try_get::<_,Option<&str>>("redacted_at")?,"createdAt":row.try_get::<_,&str>("created_at")?,"payload":payload}),
    )
}

const PROJECTION: &str = "json_build_object('id',id,'hostKind',host_kind,'hostId',host_id,'initiatorId',initiator_id,'title',title,'pinned',pinned,'position',position,'resolvedAt',resolved_at,'deletedAt',deleted_at,'lastActiveAt',last_active_at,'createdAt',created_at)";

/// Authorized by the writer under the thread lock. A delete or leave still returns the resulting view.
pub(crate) async fn after_write(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
) -> Result<Value, Error> {
    let thread = thread_after_write(tx, actor, id).await?;
    detail(tx, thread, &active(tx, &[id.to_owned()]).await?).await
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
    crate::thread_titles::add(tx, actor, std::slice::from_mut(&mut thread)).await?;
    Ok(thread)
}
