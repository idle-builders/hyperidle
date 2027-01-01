use crate::{
    document_rows::{PROJECTION, VISIBLE},
    document_tree as tree,
    user_edit::strip_leading_title_heading,
};
use hyperidle_pg::Transaction;
use serde_json::{Value, json};

use crate::changes::{Error, Saved, problem, record_change};
fn stale() -> Error {
    problem(
        json!({"code":"stale","message":"The document changed since you read it — open it again and retry."}),
    )
}

/// The document as stored and whether `actor` sees it, its row locked until the transaction ends.
pub(crate) async fn lookup(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
) -> Result<Option<(Value, bool)>, Error> {
    let sql = format!(
        "SELECT {PROJECTION},coalesce({VISIBLE},false) FROM documents d WHERE d.id=$2 FOR UPDATE"
    );
    let Some(row) = tx.query_opt(&sql, &[&actor, &id]).await? else {
        return Ok(None);
    };
    Ok(Some((
        serde_json::from_str(row.try_get(0)?).map_err(|e| {
            crate::changes::unavailable(format!("stored document projection JSON: {e}"))
        })?,
        row.try_get(1)?,
    )))
}

async fn check_parent(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
    kind: &str,
    parent: &str,
    scope: &str,
) -> Result<(), Error> {
    let exists = match kind {
        "document" => {
            let sql = format!(
                "SELECT coalesce({VISIBLE},false) FROM documents d WHERE d.id=$2 FOR UPDATE"
            );
            match tx.query_opt(&sql, &[&actor, &parent]).await? {
                None => false,
                Some(row) => {
                    if !row.try_get::<_, bool>(0)? {
                        return Err(problem(
                            json!({"code":"forbidden_parent","message":"You cannot see the document you named as a parent.","path":"parent"}),
                        ));
                    }
                    if let Some(p) = tree::check(tx, id, parent, scope).await? {
                        return Err(problem(p));
                    }
                    true
                }
            }
        }
        "thread" => crate::visibility::threads(tx, actor, &[parent.into()])
            .await?
            .contains(parent),
        "agent" => tx
            .query_opt("SELECT FROM users WHERE id=$1", &[&parent])
            .await?
            .is_some(),
        "task" => tx
            .query_opt("SELECT FROM tasks WHERE id=$1", &[&parent])
            .await?
            .is_some(),
        "workflow" => tx
            .query_opt("SELECT FROM workflow_steps WHERE id=$1", &[&parent])
            .await?
            .is_some(),
        _ => false,
    };
    if !exists {
        return Err(problem(
            json!({"code":"parent_not_found","message":format!("No {kind} with id '{parent}'."),"path":"parent"}),
        ));
    }
    Ok(())
}

async fn audit(
    tx: &Transaction<'_>,
    actor: &str,
    now: &str,
    prev: Option<&Value>,
    mut patch: Value,
) -> Result<crate::changes::Event, Error> {
    let kind = if prev.is_none() { "created" } else { "changed" };
    let before = prev.map(|old| {
        let mut before = json!({});
        patch.as_object_mut().unwrap().retain(|k, v| {
            if k == "id" || old[k] != *v {
                before[k] = old[k].clone();
                true
            } else {
                false
            }
        });
        before
    });
    record_change("document", tx, actor, now, kind, before, patch).await
}

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    v: &Value,
    run: &Value,
    now: &str,
) -> Result<Saved, Error> {
    let (doc, events) = save(tx, actor, v, run, now, false).await?;
    let view = crate::documents::view(tx, actor, doc).await?;
    Ok(Saved { view, events })
}
/// The saved document and what there is to tell of it, without the page around it.
pub async fn save(
    tx: &Transaction<'_>,
    actor: &str,
    v: &Value,
    run: &Value,
    now: &str,
    internal: bool,
) -> Result<(Value, Vec<crate::changes::Event>), Error> {
    // Serialize tree changes across hosts so two simultaneous moves cannot create a cycle.
    tx.query_one(
        "SELECT pg_advisory_xact_lock(104730,hashtext(current_schema()))",
        &[],
    )
    .await?;
    let id = match v["id"].as_str() {
        Some(id) => id.to_owned(),
        None => tx
            .query_one("SELECT gen_random_uuid()::text", &[])
            .await?
            .try_get(0)?,
    };
    // What was typed is told before anything else changes, so that history stays in order.
    let mut events = crate::document_typing::settle(tx, &id, now, false)
        .await?
        .unwrap_or_default();
    let old = match lookup(tx, actor, &id).await? {
        Some((_, false)) => {
            return Err(problem(
                json!({"code":"not_found","message":format!("Document {id} not found")}),
            ));
        }
        Some((row, true)) => row,
        None => Value::Null,
    };
    let create = old.is_null();
    let me=tx.query_one("SELECT kind,run,ARRAY(SELECT team_id FROM user_teams WHERE user_id=$1 ORDER BY team_id) FROM users WHERE id=$1",&[&actor]).await?;
    let caller = |key: &str| run[key].as_str().filter(|s| !s.is_empty());
    let agent = me.try_get::<_, &str>(0)? == "ai" && caller("sessionId").is_some();
    let task = caller("taskId").filter(|_| agent);
    let thread = caller("threadId").filter(|_| agent);
    let problems = crate::document_rules::problems(
        v,
        (!create).then_some(&old),
        task.is_some(),
        thread.is_some(),
        internal,
    );
    if !problems.is_empty() {
        return Err(Error::Problems(problems));
    }
    if !create && v.get("version").is_some() && v["version"].as_f64() != old["version"].as_f64() {
        return Err(stale());
    }
    let field = |key: &str| v.get(key).unwrap_or(&old[key]).as_str();
    let memory = field("as") == Some("memory");
    let title = field("title").unwrap_or_default();
    let format = field("format").unwrap_or("markdown");
    let raw = field("body").unwrap_or_default();
    let body = if format == "markdown" {
        strip_leading_title_heading(raw, title)
    } else {
        raw
    };
    let status = field("status").unwrap_or("proposed");
    let slot = if memory {
        "ordinary"
    } else {
        field("slot").unwrap_or("ordinary")
    };
    let discipline = field("discipline");
    let icon = field("icon");
    let teams: Vec<String> = me.try_get(2)?;
    let default_team = if teams.len() == 1 {
        Some(teams[0].clone())
    } else if let Some(t) = task {
        tx.query_opt("SELECT team_id FROM tasks WHERE id=$1", &[&t])
            .await?
            .map(|r| r.try_get::<_, Option<String>>(0))
            .transpose()?
            .flatten()
    } else {
        None
    };
    let (scope, owner) = if memory && !me.try_get::<_, bool>(1)? {
        ("user", Some(actor))
    } else if memory && discipline.is_some_and(|s| !s.is_empty()) {
        ("factory", None)
    } else if !memory && v["scopeKind"].is_string() {
        let scope = v["scopeKind"].as_str().unwrap();
        (
            scope,
            v["scopeId"]
                .as_str()
                .or_else(|| (scope == "user").then_some(actor)),
        )
    } else if !memory && !create {
        (old["scopeKind"].as_str().unwrap(), old["scopeId"].as_str())
    } else if let Some(t) = default_team.as_deref().filter(|s| !s.is_empty()) {
        ("team", Some(t))
    } else {
        ("factory", None)
    };
    let previous = old["parentKind"].as_str().zip(old["parentId"].as_str());
    let parent = if memory {
        None
    } else if let Some(p) = v.get("parent") {
        p["kind"].as_str().zip(p["id"].as_str())
    } else if !create {
        previous
    } else if field("as") == Some("artifact") {
        task.map(|t| ("task", t))
            .or_else(|| thread.map(|t| ("thread", t)))
    } else {
        None
    };
    if let Some((kind, p)) = parent.filter(|_| create || v.get("parent").is_some()) {
        check_parent(tx, actor, &id, kind, p, scope).await?;
        if create && let Some(issue) = tree::slot(tx, kind, p, slot).await? {
            return Err(problem(issue));
        }
    }
    let (pk, pid) = parent.unzip();
    let pos = if let Some(n) = v["position"].as_f64() {
        i32::try_from(n as i64).map_err(|e| {
            crate::changes::unavailable(format!("document position out of range: {e}"))
        })?
    } else if create || parent != previous {
        tree::position(tx, pk, pid).await?
    } else {
        old["position"].as_i64().unwrap_or_default() as i32
    };
    let patch = json!({"id":id,"title":title,"body":body,"format":format,"status":status,"slot":slot,"scopeKind":scope,"scopeId":owner,"discipline":discipline,"icon":icon,"parentKind":pk,"parentId":pid,"position":pos,"updatedBy":actor});
    let version = old["version"].as_i64().unwrap_or_default() as i32;
    let sql=format!("INSERT INTO documents AS d(id,title,body,format,status,slot,scope_kind,scope_id,discipline,icon,parent_kind,parent_id,position,updated_by,updated_at,created_at)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$15)
 ON CONFLICT(id) DO UPDATE SET title=$2,body=$3,format=$4,status=$5,slot=$6,scope_kind=$7,scope_id=$8,discipline=$9,icon=$10,parent_kind=$11,parent_id=$12,position=$13,updated_by=$14,updated_at=$15,version=d.version+1 WHERE d.version=$16 RETURNING {PROJECTION}");
    let row = tx
        .query_opt(
            &sql,
            &[
                &id,
                &title,
                &body,
                &format,
                &status,
                &slot,
                &scope,
                &owner,
                &discipline,
                &icon,
                &pk,
                &pid,
                &pos,
                &actor,
                &now,
                &version,
            ],
        )
        .await?
        .ok_or_else(stale)?;
    let doc = serde_json::from_str(row.try_get(0)?)
        .map_err(|e| crate::changes::unavailable(format!("saved document projection JSON: {e}")))?;
    events.push(audit(tx, actor, now, (!create).then_some(&old), patch).await?);
    if !create && (old["scopeKind"] != scope || old["scopeId"].as_str() != owner) {
        for child in tree::narrow(tx, &id, scope, owner, now).await? {
            let typed = child["id"].as_str().unwrap_or_default();
            let typed = crate::document_typing::settle(tx, typed, now, false).await?;
            events.extend(typed.unwrap_or_default());
            let after = json!({"id":child["id"],"scopeKind":scope,"scopeId":owner});
            events.push(
                record_change("document", tx, actor, now, "changed", Some(child), after).await?,
            );
        }
    }
    if create || old["body"] != body {
        detach(tx, actor, &id, now).await?;
    }
    Ok((doc, events))
}

/// A text that somebody wrote is theirs: no plugin writes over it.
pub(crate) async fn detach(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
    now: &str,
) -> Result<(), Error> {
    tx.execute("UPDATE plugin_contributions SET detached_at=$2, detached_by=$3 WHERE kind='document' AND entity_id=$1",&[&id,&now,&actor]).await?;
    Ok(())
}
