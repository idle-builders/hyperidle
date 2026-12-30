use super::{Door, Error, Memory, Result, lock_queue, queue_error, verify_key, verify_key_tx};
use crate::{bake, queue, relay_input};
use hyperidle_pg::blocking::{Client, GenericClient, error::SqlState};
use serde_json::{Value, json};

enum Prior {
    None,
    Active,
    Resume(Value),
}

fn map_ts(e: hyperidle_pg::blocking::Error) -> Error {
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
            return Ok(Prior::None);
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

/// The member of `thread` with this id.
fn member<'a>(thread: &'a Value, id: &str) -> Option<&'a Value> {
    thread["members"].as_array()?.iter().find(|m| m["id"] == id)
}

/// A message as a run that was already going reads it.
fn wrote(thread: &Value, sender: &str, text: &str) -> String {
    let name = member(thread, sender)
        .and_then(|m| m["name"].as_str())
        .unwrap_or(sender);
    format!("{name} (@{sender}) wrote in the conversation: {text}")
}

/// One message as a run reads the conversation.
fn line(thread: &Value, sender: &Value, payload: &Value, kind: &Value) -> Value {
    let mut line = json!({"senderId": sender, "type": kind, "payload": payload.to_string()});
    if let Some(name) = sender
        .as_str()
        .and_then(|id| member(thread, id))
        .map(|m| &m["name"])
    {
        line["senderName"] = name.clone();
    }
    line
}

/// Every message of the thread, oldest first; the server lists the newest first.
pub(super) fn transcript(thread: &Value) -> Vec<Value> {
    thread["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .map(|m| line(thread, &m["senderId"], &m["payload"], &m["type"]))
        .collect()
}

fn open_task_opt(door: &Door, id: &str) -> Result<Option<Value>> {
    match door.call("open_task", json!({"id": id})) {
        Ok(view) if view["task"]["id"].as_str() == Some(id) => Ok(Some(view)),
        Ok(_) | Err(Error::Missing | Error::Refused) => Ok(None),
        Err(e) => Err(e),
    }
}

pub(super) fn handle(
    db: &mut Client,
    door: &Door,
    me: &Value,
    row: &Value,
    now: &str,
    memory: &mut Memory,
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
    let Some(message) = relay_input::current(row, &thread) else {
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

    // A run that is going takes it at once: an answer or a verdict by the session that asked,
    // a message by the newest run in the conversation.
    let live = match message["reviewMessageId"].as_str() {
        Some(asked) => {
            let session: Option<String> = db
                .query_opt(
                    "SELECT session_id FROM review_sessions WHERE review_message_id=$1",
                    &[&asked],
                )?
                .map(|row| row.try_get(0))
                .transpose()?;
            memory
                .live
                .iter()
                .find(|run| run.agent == agent && Some(&run.session) == session.as_ref())
                .zip(message["said"].as_str().map(str::to_owned))
                .map(|(run, said)| (run, said, true))
        }
        None => memory
            .live
            .iter()
            .rev()
            .find(|run| run.agent == agent && run.thread.as_deref() == Some(thread_id))
            .zip(message["text"].as_str())
            .map(|(run, text)| (run, wrote(&thread, sender, text), false)),
    };
    if let Some((run, text, answer)) = live {
        // One at a time: the program has yet to take what it was given before.
        let busy = |sent: &super::Sent| sent.session == run.session && sent.reply.is_some();
        if memory.sent.values().any(busy) {
            return Ok(false);
        }
        if let Some(sent) = run.send(db, text, answer)? {
            memory.sent.insert(row_id.to_owned(), sent);
            match memory.taken(row_id) {
                Some(false) => {}
                taken => return Ok(taken.is_some()),
            }
        }
    }

    // One turn at a time per thread; also defers review answers while an active turn settles
    // so the producer can store its program session ID before we choose resume vs fresh turn.
    if is_busy(db, agent, thread_id, None, now)? {
        return Ok(false);
    }

    let mut resume = match prior(db, agent, thread_id, &message)? {
        Prior::None => None,
        Prior::Active => return Ok(false),
        Prior::Resume(r) => Some(r),
    };

    let mut task_run = None;
    if review {
        // Core left an approved task open for the session that asked; with none coming back,
        // the agent closes it here, only when every line of it is met.
        if resume.is_none()
            && message["decision"] == "approve"
            && let Some(id) = message["taskId"].as_str()
            && let Some(view) = open_task_opt(door, id)?
        {
            let t = &view["task"];
            if t["state"] == "in_progress"
                && t["doneWhen"]
                    .as_array()
                    .is_some_and(|lines| lines.iter().all(|l| l["state"] == "met"))
            {
                match door.call("edit_task", json!({"id": id, "state": "done"})) {
                    Ok(_) | Err(Error::Refused | Error::Missing) => {}
                    Err(e) => return Err(e),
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
            let team = &view["task"]["teamId"];
            task_run = Some(json!({
                "sourceKind": "task",
                "sourceId": id,
                "streamId": format!("task:{id}"),
                "taskId": id,
                "teamId": team,
                "userId": sender,
                "sourceCorrelation": {"taskId": id, "teamId": team, "threadId": thread_id},
            }));
        }
    }

    let identity = match door.call(
        "search_documents",
        json!({"parent":{"kind":"agent","id":agent},"slot":"agent_file","status":"active"}),
    ) {
        Ok(v) => Some(v),
        Err(Error::Missing | Error::Refused) => None,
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
                "sourceCorrelation": {"reviewMessageId": target, "threadId": thread_id, "resumedSessionId": r["sessionId"]},
            });
            for k in ["decision", "answer", "note"] {
                if let Some(v) = message.get(k) {
                    r[k] = v.clone();
                }
            }
        } else {
            if let Some(task_run) = task_run {
                request = task_run;
            }
            let text = message["text"].as_str().unwrap_or_default();
            r["decision"] = json!("message");
            r["answer"] = json!({"text": wrote(&thread, sender, text)});
        }
        r["agentConfig"] = config.clone();
        request["resume"] = r;
    } else {
        let mut lines = transcript(&thread);
        if let Some(said) = message["said"].as_str() {
            lines.push(line(
                &thread,
                &json!(sender),
                &json!({"text": said}),
                &json!("plain"),
            ));
        }
        request["transcript"] = json!(lines);
    }

    if request["sourceKind"] == "assistant" {
        let tasks = match door.call("search_tasks", json!({"threadId": thread_id})) {
            Ok(v) => v,
            Err(Error::Missing | Error::Refused) => json!([]),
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
            let about = message["said"]
                .as_str()
                .or(message["text"].as_str())
                .unwrap_or_default();
            let mut args = json!({"people": [sender], "about": about});
            if let Some(team) = config["teamId"].as_str().filter(|s| !s.is_empty()) {
                args["teamId"] = json!(team);
                request["teamId"] = json!(team);
            }
            if request.get("resume").is_none() {
                let docs = door.call("search_documents", json!({"forSession": args}))?;
                request["contextBundle"] = json!({
                    "kind": "thread",
                    "documents": bake::documents(docs.as_array().ok_or(Error::Unavailable)?),
                });
            }
        }
    }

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
