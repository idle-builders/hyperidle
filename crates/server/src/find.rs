use crate::{
    AuthenticatedUser, Failure, Workspace, app_page,
    conversation_hits::{Mode, page},
    excerpt::{excerpt, trim},
    unavailable,
};
use axum::{
    Extension, Json,
    extract::{Query, State},
    http::StatusCode,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use tokio_postgres::{Error, Transaction};

const LIMIT: usize = 5;

pub(super) async fn get(
    State(ws): State<Workspace>,
    Extension(AuthenticatedUser(actor, _)): Extension<AuthenticatedUser>,
    Query(params): Query<Vec<(String, String)>>,
) -> Result<Json<Value>, Failure> {
    let q = params
        .iter()
        .find(|(k, _)| k == "q")
        .map(|(_, v)| trim(v))
        .unwrap_or_default();
    if !(1..=200).contains(&q.chars().count()) {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(
                json!({"error":"Query parameter 'q' is required (1–200 chars)","code":"VALIDATION_ERROR"}),
            ),
        ));
    }
    let mut db = ws.inbox.db.write().await;
    let tx = db
        .build_transaction()
        .isolation_level(tokio_postgres::IsolationLevel::RepeatableRead)
        .read_only(true)
        .start()
        .await
        .map_err(|_| unavailable())?;
    let result = search(&tx, &actor, q).await;
    tx.rollback().await.map_err(|_| unavailable())?;
    result.map(Json).map_err(|_| unavailable())
}

fn snippet(text: &str, html: bool, fallback: &str, q: &str) -> Option<String> {
    if html {
        app_page::summary(text).and_then(|s| excerpt(&s, q))
    } else {
        excerpt(text, q)
    }
    .or_else(|| excerpt(fallback, q))
}
fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_default()
}

async fn search(tx: &Transaction<'_>, actor: &str, q: &str) -> Result<Value, Error> {
    let mut conversations = messages(tx, actor, q, Mode::Find).await?;
    titles(tx, &mut conversations).await?;
    let query = json!({"text":q,"limit":LIMIT});
    let tasks = crate::task_rows::rows(tx.client(), &query).await?;
    let docs = crate::document_rows::rows(tx, actor, &query).await?;
    let ids: Vec<_> = tasks
        .iter()
        .map(|t| text(t, "teamId"))
        .chain(
            docs.iter()
                .filter(|d| d["scopeKind"] == "team")
                .map(|d| text(d, "scopeId")),
        )
        .collect();
    let mut teams = HashMap::<String, String>::new();
    if !ids.is_empty() {
        for row in tx
            .query("SELECT id,name FROM teams WHERE id=ANY($1)", &[&ids])
            .await?
        {
            teams.insert(row.try_get(0)?, row.try_get(1)?);
        }
    }
    let hit = |v: &Value, body: &str, html, team: Option<&str>| json!({"id":v["id"],"title":v["title"],"at":v["updatedAt"],"team":team.and_then(|id|teams.get(id)),"snippet":snippet(body,html,text(v,"title"),q).unwrap_or_default()});
    let work: Vec<_> = tasks
        .iter()
        .map(|v| {
            hit(
                v,
                text(v, "description"),
                v["descriptionFormat"] == "html",
                v["teamId"].as_str(),
            )
        })
        .collect();
    let mut documents = vec![];
    let mut apps = vec![];
    for d in docs {
        let html = d["format"] == "html";
        let mut item = hit(
            &d,
            text(&d, "body"),
            html,
            (d["scopeKind"] == "team").then(|| text(&d, "scopeId")),
        );
        if html {
            item["kind"] = json!("document");
            item["on"] = if matches!(text(&d, "parentKind"), "thread" | "task")
                && !text(&d, "parentId").is_empty()
            {
                json!({"kind":d["parentKind"],"id":d["parentId"]})
            } else {
                Value::Null
            };
            apps.push(item);
        } else {
            documents.push(item)
        }
    }
    apps.extend(messages(tx, actor, q, Mode::Apps).await?);
    Ok(json!({"work":work,"documents":documents,"apps":apps,"conversations":conversations}))
}

fn matching_display_text(row: &Value, needle: &str) -> Option<String> {
    let raw = row["text"].as_str();
    if row["html"] == true && raw.is_some_and(|s| !s.is_empty()) {
        let html = raw.unwrap();
        [app_page::summary(html), app_page::title(html)]
            .into_iter()
            .flatten()
            .find(|s| s.to_lowercase().contains(needle))
    } else {
        [raw, row["subtitle"].as_str()]
            .into_iter()
            .flatten()
            .find(|s| s.to_lowercase().contains(needle))
            .map(str::to_owned)
    }
}

async fn messages(
    tx: &Transaction<'_>,
    actor: &str,
    q: &str,
    mode: Mode,
) -> Result<Vec<Value>, Error> {
    let mut hits: Vec<Value> = vec![];
    let mut cursor = None;
    let needle = q.to_lowercase();
    loop {
        let batch = page(tx, actor, q, cursor.as_ref(), mode).await?;
        let ids: Vec<_> = batch.iter().map(|v| text(v, "id").to_owned()).collect();
        let visible = crate::visibility::threads(tx, actor, &ids).await?;
        for v in &batch {
            let id = text(v, "id");
            if mode == Mode::Find
                && hits.len() == LIMIT
                && hits.last().is_some_and(|h| h["id"] != id)
            {
                return Ok(hits);
            }
            if !visible.contains(id) {
                continue;
            }
            if mode == Mode::Apps {
                let raw = text(v, "text");
                let title = app_page::title(raw).unwrap_or_default();
                if let Some(s) = snippet(raw, true, &title, q) {
                    hits.push(json!({"kind":"message","id":v["messageId"],"title":if title.is_empty(){"An app"}else{&title},"snippet":s,"at":v["messageAt"],"team":null,"on":{"kind":"thread","id":id}}));
                    if hits.len() == LIMIT {
                        return Ok(hits);
                    }
                }
                continue;
            }
            // Rows are contiguous per thread. A verified message can replace its title-only hit across pages.
            let same = hits.last().is_some_and(|h| h["id"] == id);
            if same && !hits.last().unwrap()["matchedMessageId"].is_null() {
                continue;
            }
            let stored = text(v, "title");
            let (message, s) =
                if let Some(s) = matching_display_text(v, &needle).and_then(|t| excerpt(&t, q)) {
                    (v["messageId"].clone(), s)
                } else if !same
                    && stored.to_lowercase().contains(&needle)
                    && let Some(s) = excerpt(stored, q)
                {
                    (Value::Null, s)
                } else {
                    continue;
                };
            if same {
                hits.pop();
            }
            let finalized = !message.is_null() || v["messageId"].is_null();
            hits.push(json!({"id":id,"title":stored,"matchedMessageId":message,"snippet":s,"team":null,"at":v["lastActiveAt"]}));
            if hits.len() == LIMIT && finalized {
                return Ok(hits);
            }
        }
        if batch.len() < 50 {
            break;
        }
        let mut last = batch.into_iter().last().unwrap();
        if mode == Mode::Find
            && (!visible.contains(text(&last, "id"))
                || hits
                    .last()
                    .is_some_and(|h| h["id"] == last["id"] && !h["matchedMessageId"].is_null()))
        {
            last["messageId"] = Value::Null;
        }
        cursor = Some(last);
    }
    Ok(hits)
}

async fn titles(tx: &Transaction<'_>, hits: &mut [Value]) -> Result<(), Error> {
    let ids: Vec<_> = hits
        .iter()
        .filter(|h| trim(text(h, "title")).is_empty())
        .map(|h| text(h, "id").to_owned())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let rows=tx.query("SELECT DISTINCT ON (thread_id) thread_id,label,html FROM messages m
 CROSS JOIN LATERAL (SELECT CASE WHEN pg_input_is_valid(payload,'jsonb') THEN payload::jsonb END p) a
 CROSS JOIN LATERAL (SELECT CASE WHEN m.type='answer' AND jsonb_typeof(p->'option')='string' AND p->>'option'<>'' THEN p->>'option' WHEN jsonb_typeof(p->'text')='string' THEN p->>'text' END label,coalesce(m.type='plain' AND p->>'format'='html',false) html) b
 WHERE thread_id=ANY($1) AND deleted_at IS NULL AND redacted_at IS NULL AND m.type IN ('plain','answer')
 AND p->'redacted' IS DISTINCT FROM 'true'::jsonb AND label IS NOT NULL ORDER BY thread_id,created_at,id",&[&ids]).await?;
    for hit in hits
        .iter_mut()
        .filter(|h| trim(text(h, "title")).is_empty())
    {
        hit["title"] = json!("Untitled conversation")
    }
    for r in rows {
        let id: &str = r.try_get(0)?;
        let raw: &str = r.try_get(1)?;
        let label = if r.try_get(2)? {
            app_page::summary(raw).unwrap_or_default()
        } else {
            raw.to_owned()
        };
        if let Some(h) = hits.iter_mut().find(|h| h["id"] == id)
            && !trim(&label).is_empty()
        {
            h["title"] = json!(String::from_utf16_lossy(
                &trim(&label).encode_utf16().take(80).collect::<Vec<_>>()
            ));
        }
    }
    Ok(())
}
