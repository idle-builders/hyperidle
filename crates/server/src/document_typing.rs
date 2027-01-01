//! Typing writes the document itself; what is told of it waits until the typing pauses.
use crate::changes::{Effects, Error, Event, Said, problem, record_change};
use hyperidle_pg::Transaction;
use serde_json::{Map, Value, json};
use std::time::Duration;

/// A burst is over this long after the last key, and at the latest this long after it began.
const DUE: &str = "(at <= clock_timestamp() - interval '1.2 seconds'
 OR since <= clock_timestamp() - interval '10 seconds')";
/// How often each copy of the server looks for one.
const LOOK: Duration = Duration::from_millis(250);

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    v: &Value,
    now: &str,
) -> Result<(Value, Effects), Error> {
    let id = v["id"].as_str().unwrap_or_default();
    // Only the document's own row is locked: typing moves nothing in the tree, so other writes
    // need not wait for it.
    let Some((old, true)) = crate::document_edit::lookup(tx, actor, id).await? else {
        return Err(problem(
            json!({"code":"not_found","message":format!("Document {id} not found")}),
        ));
    };
    let problems = crate::document_rules::problems(v, Some(&old), false, false, false);
    if !problems.is_empty() {
        return Err(Error::Problems(problems));
    }
    if old["format"] == "html" {
        return Err(problem(
            json!({"code":"html_document","message":"An app page is saved as a whole, not typed into."}),
        ));
    }
    let field = |key: &str| v.get(key).unwrap_or(&old[key]).as_str().unwrap_or_default();
    let (title, body) = (field("title"), field("body"));
    let answer = |version: i64| json!({"document":{"id":id,"version":version}});
    let version = old["version"].as_i64().unwrap_or_default();
    if old["title"] == title && old["body"] == body {
        return Ok((answer(version), Effects::default()));
    }
    if v["version"].as_f64() != old["version"].as_f64() {
        let document = json!({"id":id,"version":version,"title":old["title"],"body":old["body"]});
        return Err(problem(
            json!({"code":"stale","message":"The document changed since you read it.","document":document}),
        ));
    }
    tx.execute(
        "INSERT INTO document_typing(document_id,title_before,body_before,actor) VALUES($1,$2,$3,$4)
         ON CONFLICT(document_id) DO UPDATE SET actor=$4,at=clock_timestamp()",
        &[
            &id,
            &old["title"].as_str().unwrap_or_default(),
            &old["body"].as_str().unwrap_or_default(),
            &actor,
        ],
    )
    .await?;
    tx.execute(
        "UPDATE documents SET title=$2,body=$3,version=version+1,updated_by=$4,updated_at=$5
         WHERE id=$1",
        &[&id, &title, &body, &actor, &now],
    )
    .await?;
    let effects = Effects {
        events: vec![Event::typing(id)],
        nudges: vec![],
    };
    Ok((answer(version + 1), effects))
}

/// Ends the open burst of a document, if it has one (else `None`): records its one change, by whoever typed
/// last, and does what a saved body brings with it. With `only_due`, a burst still being typed,
/// or one whose document somebody holds, is left for the next look.
pub async fn settle(
    tx: &Transaction<'_>,
    id: &str,
    now: &str,
    only_due: bool,
) -> Result<Option<Vec<Event>>, Error> {
    // The document before its burst, as typing takes them.
    let skip = if only_due { "SKIP LOCKED" } else { "" };
    let lock = format!("SELECT FROM documents WHERE id=$1 FOR UPDATE {skip}");
    if tx.query_opt(&lock, &[&id]).await?.is_none() {
        return Ok(None);
    }
    let end = format!(
        "DELETE FROM document_typing WHERE document_id=$1 AND (NOT $2 OR {DUE})
         RETURNING title_before,body_before,actor"
    );
    let Some(burst) = tx.query_opt(&end, &[&id, &only_due]).await? else {
        return Ok(None);
    };
    let (title_before, body_before): (&str, &str) = (burst.try_get(0)?, burst.try_get(1)?);
    let actor: &str = burst.try_get(2)?;
    let row = tx
        .query_one(
            "SELECT title,body,format FROM documents WHERE id=$1",
            &[&id],
        )
        .await?;
    let title: &str = row.try_get(0)?;
    let mut body: &str = row.try_get(1)?;
    let mut events = vec![];
    if row.try_get::<_, Option<&str>>(2)?.unwrap_or("markdown") == "markdown" {
        let stripped = crate::user_edit::strip_leading_title_heading(body, title);
        if stripped != body {
            body = stripped;
            tx.execute(
                "UPDATE documents SET body=$2,version=version+1 WHERE id=$1",
                &[&id, &body],
            )
            .await?;
            events.push(Event::typing(id));
        }
    }
    let (mut before, mut after) = (Map::new(), Map::from_iter([("id".into(), json!(id))]));
    for (key, was, is) in [("title", title_before, title), ("body", body_before, body)] {
        if was != is {
            before.insert(key.into(), was.into());
            after.insert(key.into(), is.into());
        }
    }
    if body_before != body {
        crate::document_edit::detach(tx, actor, id, now).await?;
    }
    if !before.is_empty() {
        let (before, after) = (Some(before.into()), after.into());
        events.push(record_change("document", tx, actor, now, "changed", before, after).await?);
    }
    Ok(Some(events))
}

impl crate::Inbox {
    /// Settles every burst that is due, each by itself and once, however many copies look.
    pub async fn settle_typing(&self) -> Result<usize, crate::clock::TickFailed> {
        let due = format!("SELECT document_id FROM document_typing WHERE {DUE} ORDER BY since");
        let rows = self
            .reader()
            .await
            .query(&due, &[])
            .await
            .map_err(|error| {
                crate::log_cause(&error);
                crate::clock::TickFailed
            })?;
        let (mut settled, mut failed) = (0, false);
        for row in rows {
            let id: &str = row.get(0);
            let done: Result<(), Error> = async {
                let mut db = self.db.write().await;
                let tx = db.transaction().await?;
                let ended = settle(&tx, id, &crate::now(), true).await?;
                let found = usize::from(ended.is_some());
                let mut said = Said::default();
                said.effects(Effects {
                    events: ended.unwrap_or_default(),
                    nudges: vec![],
                });
                self.commit(tx, said).await?;
                settled += found;
                Ok(())
            }
            .await;
            failed |= done.is_err();
        }
        if failed {
            return Err(crate::clock::TickFailed);
        }
        Ok(settled)
    }

    pub async fn run_typing_until(&self, stop: tokio::sync::oneshot::Receiver<()>) {
        crate::clock::cadence(LOOK, stop, async || {
            if self.settle_typing().await.is_err() {
                hyperidle_domain::log::error(
                    "server.document-typing",
                    "settling what was typed failed",
                    Value::Null,
                );
            }
            !self.db.read().await.is_closed()
        })
        .await
    }
}
