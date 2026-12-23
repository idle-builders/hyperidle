use super::{Door, Error, Result, lock_queue, queue_error, verify_key, verify_key_tx};
use crate::{
    bake, queue, relay_input,
    transcript::{clip_text, speaker_label, thread_transcript},
};
use postgres::{Client, GenericClient, error::SqlState};
use serde_json::{Value, json};

enum Prior {
    None,
    Active,
    Unresumable { task_id: Option<String> },
    Resume(Value),
}

fn map_ts(e: postgres::Error) -> Error {
    if matches!(
        e.code(),
        Some(&SqlState::INVALID_DATETIME_FORMAT | &SqlState::DATETIME_FIELD_OVERFLOW)
    ) {
        Error::Unavailable
    } else {
        Error::Storage(e)
    }
}

fn already_queued(
    db: &mut impl GenericClient,
    agent: &str,
    row_key: &str,
    review_key: Option<&str>,
) -> Result<bool> {
    Ok(db
        .query_opt(
            "SELECT FROM agent_session_requests
             WHERE agent_id=$1
               AND (idempotency_key=$2 OR ($3::text IS NOT NULL AND idempotency_key=$3))",
            &[&agent, &row_key, &review_key],
        )?
        .is_some())
}

fn is_busy(
    db: &mut impl GenericClient,
    agent: &str,
    thread_id: &str,
    target_stream: Option<&str>,
    now: &str,
) -> Result<bool> {
    let thread_stream = format!("thread:{thread_id}");
    let task_stream = target_stream.filter(|s| s.starts_with("task:"));
    let row = db
        .query_opt(
            "SELECT FROM agent_session_requests
             WHERE (
                 status='running'
                 OR (
                     status IN ('pending','claimed')
                     AND (
                         retry_after IS NULL
                         OR NOT pg_input_is_valid(retry_after,'timestamptz')
                         OR retry_after::timestamptz<=$5::text::timestamptz
                     )
                 )
             )
             AND (
                 (
                     agent_id=$1
                     AND (
                         stream_id=$2
                         OR ($4::text IS NOT NULL AND stream_id=$4)
                         OR CASE WHEN pg_input_is_valid(payload_json,'jsonb')
                                 THEN payload_json::jsonb->>'callingThreadId'=$3
                                 ELSE false END
                     )
                 )
                 OR ($6::text IS NOT NULL AND stream_id=$6)
             )
             LIMIT 1",
            &[
                &agent,
                &thread_stream,
                &thread_id,
                &target_stream,
                &now,
                &task_stream,
            ],
        )
        .map_err(map_ts)?;
    Ok(row.is_some())
}

fn prior(db: &mut Client, agent: &str, thread: &str, message: &Value) -> Result<Prior> {
    if let Some(review) = message["reviewMessageId"].as_str() {
        let found = db.query_opt(
            "SELECT s.id, s.state, NULLIF(s.harness_session_id,''), s.sandbox_snapshot,
                    NULLIF(s.task_id,''),
                    EXISTS(
                        SELECT FROM agent_session_requests r
                        WHERE r.agent_id=$1 AND r.status='running'
                          AND (r.session_id=s.id OR (s.request_id IS NOT NULL AND r.id=s.request_id))
                    )
             FROM review_sessions rs
             JOIN sessions s ON s.id=rs.session_id
             WHERE rs.review_message_id=$2 AND s.agent_id=$1
             ORDER BY s.started_at DESC, s.id DESC
             LIMIT 1",
            &[&agent, &review],
        )?;
        let Some(row) = found else {
            return Ok(Prior::None);
        };
        let state: &str = row.try_get(1)?;
        let running: bool = row.try_get(5)?;
        if state == "active" || running {
            return Ok(Prior::Active);
        }
        let session_task: Option<String> = row.try_get(4)?;
        let Some(harness) = row.try_get::<_, Option<&str>>(2)? else {
            return Ok(Prior::Unresumable {
                task_id: session_task,
            });
        };
        let mut resume = json!({
            "sessionId": row.try_get::<_, &str>(0)?,
            "harnessSessionId": harness,
            "sandboxPath": row.try_get::<_, Option<&str>>(3)?,
            "threadId": thread,
            "agentId": agent,
        });
        if let Some(task) = session_task.as_deref().or(message["taskId"].as_str()) {
            resume["taskId"] = json!(task);
        }
        return Ok(Prior::Resume(resume));
    }

    if !message["text"].is_string() {
        return Ok(Prior::None);
    }
    let found = db.query_opt(
        "SELECT s.id, NULLIF(s.harness_session_id,''), NULLIF(s.sandbox_snapshot,''), NULLIF(s.task_id,'')
         FROM sessions s
         WHERE s.agent_id=$1
           AND s.state='done'
           AND NULLIF(s.sandbox_snapshot,'') IS NOT NULL
           AND NULLIF(s.harness_session_id,'') IS NOT NULL
           AND CASE WHEN pg_input_is_valid(s.source_correlation_json,'jsonb')
                    THEN s.source_correlation_json::jsonb->>'threadId'=$2
                    ELSE false END
         ORDER BY s.started_at DESC, s.id DESC
         LIMIT 1",
        &[&agent, &thread],
    )?;
    let Some(row) = found else {
        return Ok(Prior::None);
    };
    let Some(harness) = row.try_get::<_, Option<&str>>(1)? else {
        return Ok(Prior::None);
    };
    let Some(sandbox) = row.try_get::<_, Option<&str>>(2)? else {
        return Ok(Prior::None);
    };
    let mut resume = json!({
        "sessionId": row.try_get::<_, &str>(0)?,
        "harnessSessionId": harness,
        "sandboxPath": sandbox,
        "threadId": thread,
        "agentId": agent,
    });
    if let Some(task) = row.try_get::<_, Option<&str>>(3)? {
        resume["taskId"] = json!(task);
    }
    Ok(Prior::Resume(resume))
}

fn open_task_opt(door: &Door, id: &str) -> Result<Option<Value>> {
    match door.call("open_task", json!({"id": id})) {
        Ok(view) if view["task"]["id"].as_str() == Some(id) => Ok(Some(view)),
        Ok(_) | Err(Error::Missing) => Ok(None),
        Err(e) => Err(e),
    }
}

fn task_allowed(view: &Value, agent: &str) -> bool {
    match view["task"].get("ownerAgentId") {
        None | Some(Value::Null) => true,
        Some(Value::String(owner)) => owner.is_empty() || owner == agent,
        _ => false,
    }
}

pub(super) fn handle(
    db: &mut Client,
    door: &Door,
    me: &Value,
    row: &Value,
    now: &str,
) -> Result<bool> {
    let agent = me["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unavailable)?;
    let row_id = row["id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::Unavailable)?;
    let review = row["reason"] == "review_answered";
    let Some(thread_id) = (if review {
        &row["change"]["objectId"]
    } else {
        &row["objectId"]
    })
    .as_str()
    .filter(|id| !id.is_empty()) else {
        return Ok(true);
    };
    let thread = match door.call("open_thread", json!({"id": thread_id})) {
        Err(Error::Missing) => return Ok(true),
        v => v?,
    };
    let Some(message) = relay_input::current(agent, row, &thread) else {
        return Ok(true);
    };
    let sender = message["senderId"].as_str().ok_or(Error::Unavailable)?;
    let mid = message["messageId"].as_str().ok_or(Error::Unavailable)?;
    let stream = format!("thread:{thread_id}");
    let row_key = format!("inbox:{row_id}");
    let review_key = message["reviewMessageId"]
        .as_str()
        .map(|target| format!("review-verdict:{target}"));

    if already_queued(db, agent, &row_key, review_key.as_deref())? {
        verify_key(db, agent, door.key)?;
        return Ok(true);
    }

    // One turn at a time per thread; also defers review answers while an active turn settles
    // so the producer can store its program session ID before we choose resume vs fresh turn.
    if is_busy(db, agent, thread_id, None, now)? {
        return Ok(false);
    }

    let (mut resume, linked_task_id) = match prior(db, agent, thread_id, &message)? {
        Prior::None => (None, None),
        Prior::Active => return Ok(false),
        Prior::Unresumable { task_id } => (None, task_id),
        Prior::Resume(r) => (Some(r), None),
    };

    let mut context = None;
    if review {
        let asked_task_id = message["taskId"].as_str().filter(|id| !id.is_empty());
        let context_task_id = resume
            .as_ref()
            .and_then(|r| r["taskId"].as_str())
            .or(linked_task_id.as_deref())
            .or(asked_task_id);
        let mut cached_view: Option<(&str, Option<Value>)> = None;
        if resume.is_none()
            && message["decision"] == "approve"
            && let Some(id) = asked_task_id
        {
            let mut view = open_task_opt(door, id)?;
            if let Some(ref v) = view {
                let t = &v["task"];
                if task_allowed(v, agent)
                    && t["state"] == "in_progress"
                    && t["doneWhen"]
                        .as_array()
                        .is_some_and(|lines| lines.iter().all(|l| l["state"] == "met"))
                {
                    match door.call("edit_task", json!({"id": id, "state": "done"})) {
                        Ok(_) => view = open_task_opt(door, id)?,
                        Err(Error::Refused | Error::Missing) => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            cached_view = Some((id, view));
        }
        if let Some(id) = context_task_id {
            let view = match cached_view {
                Some((cached_id, view)) if cached_id == id => view,
                _ => open_task_opt(door, id)?,
            };
            if let Some(view) = view
                && task_allowed(&view, agent)
            {
                let Some(baked) = door.task(me, &view)? else {
                    return Ok(false);
                };
                if baked.get("contextBundle").is_some() {
                    context = Some(baked);
                }
            }
        }
    } else if let Some(id) = resume
        .as_ref()
        .and_then(|r| r["taskId"].as_str())
        .map(str::to_owned)
    {
        let view = open_task_opt(door, &id)?;
        let can_resume_task = view.as_ref().is_some_and(|v| {
            let t = &v["task"];
            t["ownerAgentId"].as_str() == Some(agent)
                && t["threadId"].as_str() == Some(thread_id)
                && matches!(
                    t["state"].as_str(),
                    Some("ready" | "accepted" | "in_progress")
                )
                && t["paused"].is_null()
        });
        if !can_resume_task {
            resume = None;
        } else if let Some(view) = view {
            if is_busy(db, agent, thread_id, Some(&format!("task:{id}")), now)? {
                return Ok(false);
            }
            let Some(baked) = door.task(me, &view)? else {
                return Ok(false);
            };
            context = Some(baked);
        }
    }

    let identity = match door.call(
        "search_documents",
        json!({"parent":{"kind":"agent","id":agent},"slot":"agent_file","status":"active"}),
    ) {
        Ok(v) => Some(v),
        Err(Error::Missing) => None,
        Err(e) => return Err(e),
    };
    let persona = match identity.as_ref() {
        Some(v) => v
            .as_array()
            .ok_or(Error::Unavailable)?
            .first()
            .and_then(|d| d["body"].as_str()),
        None => None,
    };
    let config = bake::config(me, persona);
    let mut transcript = thread_transcript(&thread, Some(mid));
    let mut request = json!({
        "sourceKind": "assistant",
        "sourceId": mid,
        "streamId": stream,
        "userId": sender,
        "sourceCorrelation": {"threadId": thread_id, "messageId": mid, "userId": sender, "agentId": agent},
    });
    let mut key = row_key.clone();
    if let Some(mut r) = resume {
        if review {
            let target = message["reviewMessageId"]
                .as_str()
                .ok_or(Error::Unavailable)?;
            key = format!("review-verdict:{target}");
            request = json!({
                "sourceKind": "review_resume",
                "sourceId": target,
                "streamId": format!("review_resume:{target}"),
                "taskId": r["taskId"],
                "teamId": config["teamId"],
                "sourceCorrelation": {"reviewMessageId": target, "threadId": thread_id, "resumedSessionId": r["sessionId"]},
            });
            for k in ["decision", "answer", "note"] {
                if let Some(v) = message.get(k) {
                    r[k] = v.clone();
                }
            }
        } else {
            if let Some(ref ctx) = context {
                request = ctx.clone();
                request["userId"] = json!(sender);
            }
            let sender_name = speaker_label(&thread, sender);
            let text = clip_text(message["text"].as_str().unwrap_or_default(), 2000);
            r["decision"] = json!("message");
            r["answer"] =
                json!({"text": format!("{sender_name} wrote in the conversation: {text}")});
        }
        r["agentConfig"] = config.clone();
        request["resume"] = r;
    } else if let Some(said) = message["said"].as_str() {
        let mut line = json!({
            "senderId": sender,
            "type": "plain",
            "payload": json!({"text": clip_text(said, 2000)}).to_string(),
        });
        if let Some(m) = thread["members"]
            .as_array()
            .and_then(|ms| ms.iter().find(|m| m["id"] == sender))
        {
            if let Some(name) = m.get("name") {
                line["senderName"] = name.clone();
            }
            if let Some(is_agent) = m.get("isAgent") {
                line["senderIsAgent"] = is_agent.clone();
            }
        }
        transcript.push(line);
    }

    if let Some(ctx) = context {
        for k in ["contextBundle", "taskNotes", "taskReferences"] {
            if let Some(v) = ctx.get(k) {
                request[k] = v.clone();
            }
        }
        if request["sourceKind"] == "review_resume" {
            request["teamId"] = ctx["contextBundle"]["team"]["id"].clone();
        }
    }

    if request["sourceKind"] == "assistant" {
        let tasks = match door.call("search_tasks", json!({"threadId": thread_id})) {
            Ok(v) => v,
            Err(Error::Missing) => json!([]),
            Err(e) => return Err(e),
        };
        if let Some(task_id) = tasks[0]["id"].as_str().filter(|id| !id.is_empty())
            && let Some(owner) = tasks[0]["ownerAgentId"]
                .as_str()
                .filter(|o| !o.is_empty() && *o != agent)
        {
            request["shareRepoOf"] = json!({"taskId": task_id, "agentId": owner});
        }
        if me["run"] == true {
            let mut args = json!({
                "people": [sender],
                "about": clip_text(
                    message["said"]
                        .as_str()
                        .or(message["text"].as_str())
                        .unwrap_or_default(),
                    1000,
                ),
            });
            if let Some(team) = config["teamId"].as_str().filter(|s| !s.is_empty()) {
                args["teamId"] = json!(team);
                request["teamId"] = json!(team);
            }
            if request.get("contextBundle").is_none() && request.get("resume").is_none() {
                let docs = door.call("search_documents", json!({"forSession": args}))?;
                request["contextBundle"] = json!({
                    "kind": "thread",
                    "documents": bake::documents(docs.as_array().ok_or(Error::Unavailable)?),
                });
            }
        }
    }

    request["transcript"] = json!(transcript);
    request["callingThreadId"] = json!(thread_id);
    request["agentConfig"] = config;
    request["defaultAgentId"] = json!(agent);

    let mut tx = db.transaction()?;
    lock_queue(&mut tx)?;
    verify_key_tx(&mut tx, agent, door.key)?;
    if already_queued(&mut tx, agent, &row_key, review_key.as_deref())? {
        return Ok(true);
    }
    if is_busy(&mut tx, agent, thread_id, request["streamId"].as_str(), now)? {
        return Ok(false);
    }
    queue::enqueue(&mut tx, &request, &key, now).map_err(queue_error)?;
    tx.commit()?;
    Ok(true)
}
