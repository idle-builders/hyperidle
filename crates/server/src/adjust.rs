use crate::{
    changes::{Error, Saved, problem, record_change},
    input::{Field, parse_fields},
};
use hyperidle_pg::Transaction;
use serde_json::{Value, json};
use std::collections::HashSet;

pub fn parse(input: Value) -> Result<Value, Vec<Value>> {
    use crate::input::Rule::*;
    parse_fields(
        Object(
            &[
                Field("id", Nonempty, false),
                Field("host", crate::conversations::HOST, false),
                Field("title", Nullable(&TextLimit(512, false)), false),
                Field("members", Array(&Nonempty, true), false),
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
                            Field("huddle", Enum(&["join", "leave"]), false),
                        ],
                        true,
                    ),
                    false,
                ),
            ],
            true,
        ),
        input,
    )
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

/// A person in a call, who gave a sign just now.
pub(crate) const IN_CALL: &str = "INSERT INTO huddle_presence(huddle_id,user_id) VALUES($1,$2)
    ON CONFLICT(huddle_id,user_id) DO UPDATE SET seen=clock_timestamp()";

/// Takes a person out of a call as their button does, whatever they may still see.
pub(crate) async fn leave(
    tx: &Transaction<'_>,
    actor: &str,
    thread: &str,
    huddle: &str,
    now: &str,
) -> Result<crate::changes::Event, Error> {
    let msg = json!({"id":huddle,"huddle":"leave"});
    let after = json!({"id":thread,"message":message(tx, actor, thread, &msg, now).await?});
    let before = Some(json!({"id":thread}));
    record_change("thread", tx, actor, now, "changed", before, after).await
}

async fn message(
    tx: &Transaction<'_>,
    actor: &str,
    thread: &str,
    msg: &Value,
    now: &str,
) -> Result<Value, Error> {
    let id = msg["id"].as_str().unwrap();
    let row=tx.query_opt("SELECT type,payload,EXISTS(SELECT FROM users WHERE id=$3 AND kind='human') FROM messages WHERE id=$1 AND thread_id=$2 FOR UPDATE",&[&id,&thread,&actor]).await?
 .ok_or_else(||problem(json!({"code":"not_found","message":format!("Message {id} not found in this thread")})))?;
    let payload: Value = serde_json::from_str(row.try_get(1)?).unwrap_or(Value::Null);
    let (patch, after) =
        crate::adjust_message::patch(row.try_get(0)?, &payload, msg, actor, row.try_get(2)?, now)
            .map_err(problem)?;
    tx.execute("UPDATE messages SET payload=coalesce($2,payload),resolved_at=CASE WHEN $3 THEN $4 ELSE resolved_at END WHERE id=$1",&[&id,&patch.get("payload").map(Value::to_string),&patch.get("resolvedAt").is_some(),&patch["resolvedAt"].as_str()]).await?;
    match msg["huddle"].as_str() {
        Some("join") => tx.execute(IN_CALL, &[&id, &actor]).await?,
        Some(_) => {
            let left = "DELETE FROM huddle_presence WHERE huddle_id=$1 AND user_id=$2";
            tx.execute(left, &[&id, &actor]).await?
        }
        None => 0,
    };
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
) -> Result<Saved, Error> {
    let issues = problems(input);
    if !issues.is_empty() {
        return Err(Error::Problems(issues));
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
            after["message"] = message(tx, actor, id, msg, now).await?
        }
        if input.get("members").is_some() {
            let next = unique(ids(input, "members").into_iter());
            let same = next.len() == current.len() && next.iter().all(|m| current.contains(m));
            if !same {
                before["members"] = json!(current);
                state["members"] = json!(next);
                after["members"] = json!(next);
            }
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
    let view = crate::conversations::after_write(tx, actor, &id).await?;
    Ok(Saved { view, events })
}
