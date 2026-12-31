use crate::{
    Failure, Person, Workspace,
    conversation_hits::{Mode, page},
    excerpt::{excerpt, trim},
};
use hyperidle_domain::app_page;
use hyperidle_http::form_decode;
use hyperidle_pg::{Error, Transaction};
use serde_json::{Value, json};
use std::collections::HashMap;

const LIMIT: usize = 5;

pub(super) async fn get(
    ws: &Workspace,
    Person {
        id: actor, hash, ..
    }: Person,
    query: Option<&str>,
    disconnected: impl std::future::Future<Output = ()>,
) -> Result<Option<Value>, Failure> {
    let params = form_decode(query.unwrap_or_default());
    let q = params
        .iter()
        .find(|(k, _)| k == "q")
        .map(|(_, v)| trim(v))
        .unwrap_or_default();
    if !(1..=200).contains(&q.chars().count()) {
        return Err((
            400,
            json!({"error":"Query parameter 'q' is required (1–200 chars)","code":"VALIDATION_ERROR"}),
        ));
    }
    let mut db = tokio::select! {
        biased;
        db = ws.inbox.reader() => db,
        () = disconnected => return Ok(None),
    };
    let tx = ws.snapshot(&mut db, &actor, &hash).await?;
    search(&tx, &actor, q)
        .await
        .map(Some)
        .map_err(crate::internal)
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

async fn messages(
    tx: &Transaction<'_>,
    actor: &str,
    q: &str,
    mode: Mode,
) -> Result<Vec<Value>, Error> {
    let mut hits: Vec<Value> = vec![];
    let mut cursor = None;
    loop {
        let batch = page(tx, actor, q, cursor.as_ref(), mode).await?;
        let ids: Vec<_> = batch.iter().map(|v| text(v, "id").to_owned()).collect();
        let visible = crate::visibility::threads(tx, actor, &ids).await?;
        for v in &batch {
            let id = text(v, "id");
            if !visible.contains(id) {
                continue;
            }
            if mode == Mode::Apps {
                let raw = text(v, "text");
                let (title, summary) = app_page::about(raw);
                let title = title.unwrap_or_default();
                if let Some(s) = summary
                    .and_then(|s| excerpt(&s, q))
                    .or_else(|| excerpt(&title, q))
                {
                    hits.push(json!({"kind":"message","id":v["messageId"],"title":if title.is_empty(){"An app"}else{&title},"snippet":s,"at":v["messageAt"],"team":null,"on":{"kind":"thread","id":id}}));
                    if hits.len() == LIMIT {
                        return Ok(hits);
                    }
                }
                continue;
            }
            // Rows are contiguous per thread: its first row with something to show is its hit.
            if hits.last().is_some_and(|h| h["id"] == id) {
                continue;
            }
            let raw = v["text"].as_str();
            let (shown, name) = match raw {
                Some(html) if v["html"] == true && !html.is_empty() => {
                    let (name, shown) = app_page::about(html);
                    (shown, name)
                }
                _ => (raw.map(str::to_owned), None),
            };
            let stored = text(v, "title");
            let Some(s) = [shown.as_deref(), name.as_deref(), Some(stored)]
                .into_iter()
                .flatten()
                .find_map(|t| excerpt(t, q))
            else {
                continue;
            };
            hits.push(
                json!({"id":id,"title":stored,"snippet":s,"team":null,"at":v["lastActiveAt"]}),
            );
            if hits.len() == LIMIT {
                return Ok(hits);
            }
        }
        if batch.len() < 50 {
            break;
        }
        let mut last = batch.into_iter().last().unwrap();
        if mode == Mode::Find
            && (!visible.contains(text(&last, "id"))
                || hits.last().is_some_and(|h| h["id"] == last["id"]))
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
    let rows=tx.query("SELECT DISTINCT ON (thread_id) thread_id,p->>'text',coalesce(p->>'format'='html',false) FROM messages
 CROSS JOIN LATERAL (SELECT CASE WHEN pg_input_is_valid(payload,'jsonb') THEN payload::jsonb END p) a
 WHERE thread_id=ANY($1) AND deleted_at IS NULL AND redacted_at IS NULL
 AND p->'redacted' IS DISTINCT FROM 'true'::jsonb AND jsonb_typeof(p->'text')='string' ORDER BY thread_id,created_at,id",&[&ids]).await?;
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
