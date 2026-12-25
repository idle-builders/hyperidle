use crate::{
    changes::{Error, Saved, problem, record_change},
    input::{Field, validate},
};
use serde_json::{Value, json};
use std::collections::HashSet;
use tokio_postgres::Transaction;

pub fn parse(mut input: Value) -> Result<Value, Vec<Value>> {
    use crate::input::Rule::*;
    let mut errors = vec![];
    validate(
        Object(
            &[
                Field("id", Nonempty, false),
                Field("host", crate::conversations::HOST, false),
                Field("title", Nullable(&TextLimit(512, false)), false),
                Field("members", Array(&Nonempty, true), false),
                Field("addMembers", Array(&Nonempty, true), false),
                Field("removeMembers", Array(&Nonempty, true), false),
                Field("resolved", Boolean, false),
                Field("pinned", Boolean, false),
                Field(
                    "position",
                    Integer {
                        min: 0,
                        max: Some(i32::MAX as i64),
                    },
                    false,
                ),
                Field("deleted", Boolean, false),
                Field(
                    "message",
                    Object(
                        &[
                            Field("id", Nonempty, true),
                            Field("resolved", Boolean, false),
                            Field("change", Enum(&["applied", "dismissed"]), false),
                            Field(
                                "proposal",
                                Object(
                                    &[
                                        Field("state", Enum(&["applied", "dismissed"]), true),
                                        Field("version", Positive, true),
                                        Field("from", TextLimit(16384, false), true),
                                        Field("to", TextLimit(16384, false), true),
                                        Field("start", Integer { min: 0, max: None }, true),
                                        Field("end", Integer { min: 0, max: None }, true),
                                    ],
                                    true,
                                ),
                                false,
                            ),
                            Field("huddle", Enum(&["join", "leave"]), false),
                        ],
                        true,
                    ),
                    false,
                ),
            ],
            true,
        ),
        Some(&input),
        &mut vec![],
        &mut errors,
    );
    if !errors.is_empty() {
        return Err(errors);
    }
    if let Some(n) = input["position"].as_f64() {
        input["position"] = json!(n as i32);
    }
    Ok(input)
}
pub fn problems(input: &Value) -> Vec<Value> {
    let mut problems = vec![];
    let existing = input.get("id").is_some();
    if existing && input.as_object().unwrap().len() == 1 {
        problems.push(
            json!({"code":"adjust_empty","message":"Adjust must change something.","path":"id"}),
        )
    }
    if existing && input.get("host").is_some() {
        problems.push(json!({"code":"adjust_host_on_existing","message":"Host may only be set when creating a thread.","path":"host"}))
    }
    if existing && input.get("members").is_some() {
        problems.push(json!({"code":"adjust_members_on_existing","message":"Members may only be listed when creating a thread. Use addMembers and removeMembers.","path":"members"}))
    }
    for field in ["addMembers", "removeMembers"] {
        if !existing && input.get(field).is_some() {
            problems.push(json!({"code":"adjust_members_on_new","message":"List the members of a new thread in members.","path":field}))
        }
    }
    let (add, remove) = (ids(input, "addMembers"), ids(input, "removeMembers"));
    if add.iter().any(|id| remove.contains(id)) {
        problems.push(json!({"code":"adjust_member_conflict","message":"The same member cannot be both added and removed.","path":"removeMembers"}))
    }
    if let Some(msg) = input.get("message") {
        if !existing {
            problems.push(json!({"code":"adjust_message_needs_thread","message":"Name the thread the message is in.","path":"message"}))
        }
        if msg.as_object().unwrap().len() == 1 {
            problems.push(json!({"code":"adjust_message_empty","message":"Resolve or reopen the comment, apply or dismiss its change, or join/leave a huddle.","path":"message"}))
        }
    }
    problems
}

fn proposal_changed() -> Error {
    problem(
        json!({"code":"stale","message":"The proposal or document changed. Reopen the proposal."}),
    )
}

fn offset(body: &str, index: u64) -> Option<usize> {
    let mut left = index;
    for (byte, c) in body.char_indices() {
        if left == 0 {
            return Some(byte);
        }
        left = left.checked_sub(c.len_utf16() as u64)?;
    }
    (left == 0).then_some(body.len())
}

async fn apply(
    tx: &Transaction<'_>,
    actor: &str,
    doc: &str,
    decision: &Value,
    now: &str,
) -> Result<Saved, Error> {
    let row = tx
        .query_opt(
            "SELECT body FROM documents WHERE id=$1 AND format='markdown' AND status='active'",
            &[&doc],
        )
        .await?
        .ok_or_else(proposal_changed)?;
    let body: &str = row.try_get(0)?;
    let at = |field: &str| {
        decision[field]
            .as_u64()
            .and_then(|i| offset(body, i))
            .ok_or_else(proposal_changed)
    };
    let range = at("start")?..at("end")?;
    if body.get(range.clone()) != decision["from"].as_str() {
        return Err(proposal_changed());
    }
    let mut next = body.to_owned();
    next.replace_range(range, decision["to"].as_str().ok_or_else(proposal_changed)?);
    let edit =
        crate::document_input::edit(json!({"id":doc,"version":decision["version"],"body":next}))
            .map_err(Error::Problems)?;
    let saved = crate::document_edit::write(tx, actor, &edit, &Value::Null, now).await?;
    if saved.view["document"]["body"] != next {
        return Err(proposal_changed());
    }
    Ok(saved)
}

async fn message(
    tx: &Transaction<'_>,
    actor: &str,
    thread: &str,
    msg: &Value,
    now: &str,
    document: Option<&str>,
    events: &mut Vec<crate::changes::Event>,
) -> Result<Value, Error> {
    let id = msg["id"].as_str().unwrap();
    let row=tx.query_opt("SELECT type,payload,deleted_at IS NOT NULL OR redacted_at IS NOT NULL,EXISTS(SELECT FROM users WHERE id=$3 AND kind='human') FROM messages WHERE id=$1 AND thread_id=$2 FOR UPDATE",&[&id,&thread,&actor]).await?
 .ok_or_else(||problem(json!({"code":"not_found","message":format!("Message {id} not found in this thread")})))?;
    let payload: Value = serde_json::from_str(row.try_get(1)?).unwrap_or(Value::Null);
    if row.try_get::<_, bool>(2)? || payload["redacted"] == true {
        return Err(problem(
            json!({"code":"message_changed","message":"The message changed before this write."}),
        ));
    }
    let normalized;
    let decision = msg.get("proposal");
    let msg = if let Some(d) = decision {
        let anchor = &payload["anchor"];
        let spot = &anchor["spot"];
        if msg.as_object().map(|o| o.len()) != Some(2)
            || document.is_none()
            || anchor["part"].as_str() != document
            || !anchor["review"].is_null()
            || spot["kind"] != "range"
            || spot["start"] != d["start"]
            || spot["end"] != d["end"]
            || payload["change"]["from"] != d["from"]
            || payload["change"]["to"] != d["to"]
        {
            return Err(proposal_changed());
        }
        normalized = json!({"id":id,"change":d["state"]});
        &normalized
    } else {
        msg
    };
    let (patch, after) =
        crate::adjust_message::patch(row.try_get(0)?, &payload, msg, actor, row.try_get(3)?, now)
            .map_err(problem)?;
    if let Some(d) = decision.filter(|d| d["state"] == "applied") {
        events.extend(
            apply(tx, actor, document.ok_or_else(proposal_changed)?, d, now)
                .await?
                .events,
        );
    }
    tx.execute("UPDATE messages SET payload=coalesce($2,payload),resolved_at=CASE WHEN $3 THEN $4 ELSE resolved_at END WHERE id=$1",&[&id,&patch.get("payload").map(Value::to_string),&patch.get("resolvedAt").is_some(),&patch["resolvedAt"].as_str()]).await?;
    Ok(after)
}
fn ids<'a>(input: &'a Value, field: &str) -> Vec<&'a str> {
    input[field]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}
fn unique<'a>(ids: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut seen = HashSet::new();
    ids.filter(|s| seen.insert(*s)).map(str::to_owned).collect()
}

pub(crate) async fn readable(
    tx: &Transaction<'_>,
    actor: &str,
    kind: &str,
    host: &str,
) -> Result<bool, Error> {
    if kind != "document" {
        return Ok(true);
    }
    if actor == "system:propagation" {
        return Ok(false);
    }
    let sql = format!(
        "SELECT 1 FROM documents d WHERE d.id=$2 AND {} FOR SHARE",
        crate::document_rows::VISIBLE
    );
    Ok(tx.query_opt(&sql, &[&actor, &host]).await?.is_some())
}

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    now: &str,
    include_messages: bool,
) -> Result<Saved, Error> {
    let issues = problems(input);
    if !issues.is_empty() {
        return Err(Error::Problems(issues));
    }
    if input["message"]["proposal"]["state"] == "applied" {
        // Same order as an ordinary edit: taking this after the document row can deadlock with one.
        tx.query_one(
            "SELECT pg_advisory_xact_lock(104730,hashtext(current_schema()))",
            &[],
        )
        .await?;
    }
    let mut events = vec![];
    let id = if let Some(id) = input["id"].as_str() {
        // Read under the thread lock so concurrent huddle leaves cannot overwrite each other.
        let missing =
            || problem(json!({"code":"not_found","message":format!("Thread {id} not found")}));
        let row=tx.query_opt("SELECT host_kind,host_id,participants,title,pinned,position,resolved_at,deleted_at FROM threads WHERE id=$1 FOR UPDATE",&[&id]).await?.ok_or_else(missing)?;
        let kind = row.try_get::<_, &str>(0)?;
        if !readable(tx, actor, kind, row.try_get(1)?).await? {
            return Err(missing());
        }
        let current = crate::conversations::participants(row.try_get(2)?);
        if !hyperidle_domain::access::can_read_thread(
            actor,
            kind,
            &current.iter().map(String::as_str).collect::<Vec<_>>(),
            Some(true),
        ) {
            return Err(problem(
                json!({"code":"not_a_member","message":"You are not a member of this thread."}),
            ));
        }
        let deleted = row.try_get::<_, Option<&str>>(7)?;
        if deleted.is_some() && input["deleted"] != false {
            return Err(problem(
                json!({"code":"thread_deleted","message":"This thread was deleted."}),
            ));
        }
        let mut state = json!({"title":row.try_get::<_,Option<&str>>(3)?,"members":current,"pinned":row.try_get::<_,bool>(4)?,"position":row.try_get::<_,i32>(5)?,"resolvedAt":row.try_get::<_,Option<&str>>(6)?,"deletedAt":deleted});
        let mut before = json!({"id":id});
        let mut after = before.clone();
        if let Some(msg) = input.get("message") {
            after["message"] = message(
                tx,
                actor,
                id,
                msg,
                now,
                if kind == "document" {
                    row.try_get(1)?
                } else {
                    None
                },
                &mut events,
            )
            .await?
        }
        // Applied to the list read under the lock, so another writer's change survives.
        let (add, remove) = (ids(input, "addMembers"), ids(input, "removeMembers"));
        let next = unique(
            current
                .iter()
                .map(String::as_str)
                .chain(add)
                .filter(|id| !remove.contains(id)),
        );
        if next != current {
            if next.is_empty() {
                return Err(problem(
                    json!({"code":"adjust_members_empty","message":"A thread keeps at least one member. Delete it instead.","path":"removeMembers"}),
                ));
            }
            before["members"] = json!(current);
            state["members"] = json!(next);
            after["members"] = json!(next);
        }
        for (field, key) in [
            ("title", "title"),
            ("resolved", "resolvedAt"),
            ("pinned", "pinned"),
            ("position", "position"),
            ("deleted", "deletedAt"),
        ] {
            let Some(value) = input.get(field) else {
                continue;
            };
            let new = match field {
                "deleted" | "resolved" => json!((value == true).then_some(now)),
                _ => value.clone(),
            };
            if state[key] != new {
                before[key] = state[key].take();
                state[key] = new.clone();
                after[key] = new;
            }
        }
        if before.as_object().unwrap().len() > 1 {
            tx.execute("UPDATE threads SET title=$2, participants=CASE WHEN $3 THEN $4 ELSE participants END,pinned=$5,position=$6,resolved_at=$7,deleted_at=$8 WHERE id=$1",&[&id,&state["title"].as_str(),&after.get("members").is_some(),&state["members"].to_string(),&state["pinned"].as_bool(),&(state["position"].as_i64().unwrap() as i32),&state["resolvedAt"].as_str(),&state["deletedAt"].as_str()]).await?;
        }
        if after.as_object().unwrap().len() > 1 {
            events.push(
                record_change("thread", tx, actor, now, "changed", Some(before), after).await?,
            )
        }
        id.to_owned()
    } else {
        let host = input["host"]["id"].as_str().unwrap_or(actor);
        let kind = input["host"]["kind"].as_str().unwrap_or("user");
        if !readable(tx, actor, kind, host).await? {
            return Err(problem(
                json!({"code":"not_found","message":"Document not found"}),
            ));
        }
        let members = unique(std::iter::once(actor).chain(ids(input, "members")));
        let pinned = input["pinned"].as_bool().unwrap_or(false);
        let position = input["position"].as_i64().unwrap_or(0) as i32;
        let id:String=tx.query_one("INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,title,pinned,position,last_active_at,created_at) VALUES(gen_random_uuid()::text,$1,$2,$3,$4,$5,$6,$7,$8,$8) RETURNING id",&[&kind,&host,&actor,&json!(members).to_string(),&input["title"].as_str(),&pinned,&position,&now]).await?.try_get(0)?;
        let after = json!({"id":id,"hostKind":kind,"hostId":host,"initiatorId":actor,"members":members,"title":input["title"],"pinned":pinned,"position":position,"createdAt":now});
        events.push(record_change("thread", tx, actor, now, "created", None, after).await?);
        id
    };
    let view = crate::conversations::after_write(tx, actor, &id, include_messages).await?;
    Ok(Saved { view, events })
}
