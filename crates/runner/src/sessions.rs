//! Local session state and outbound receipts commit together.
use crate::queue::{self, End, Error, Lease};
use hyperidle_storage::reports::persist_pending_report;
use postgres::{Client, Transaction, error::SqlState};
use serde_json::{Value, json};

const SESSION_LOCK_NAMESPACE: i32 = 106_516;
const MAX_RETRIES: i32 = 2;
const RUNNER_STOPPED_REASON: &str = "The runner stopped unexpectedly.";

fn normalize_timestamp(tx: &mut Transaction<'_>, ts: &str) -> Result<String, Error> {
    if ts.is_empty() {
        return Err(Error::Invalid);
    }
    let row = tx
        .query_one(
            "SELECT to_char($1::text::timestamptz AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            &[&ts],
        )
        .map_err(|e| {
            if matches!(
                e.code(),
                Some(&SqlState::INVALID_DATETIME_FORMAT | &SqlState::DATETIME_FIELD_OVERFLOW)
            ) {
                Error::Invalid
            } else {
                Error::Database(e)
            }
        })?;
    Ok(row.try_get(0)?)
}

pub(crate) fn lock_server_session(
    tx: &mut Transaction<'_>,
    server_session: &str,
) -> Result<(), Error> {
    tx.query_one(
        "SELECT pg_advisory_xact_lock($1, hashtext(COALESCE(current_schema(), '') || ':' || $2))",
        &[&SESSION_LOCK_NAMESPACE, &server_session],
    )?;
    Ok(())
}

/// Put the same work back in the queue as a new request.
fn requeue(
    tx: &mut Transaction<'_>,
    request: &str,
    after: &str,
    error: &str,
    at: &str,
    attempt: i32,
) -> Result<(), Error> {
    tx.execute(
        "INSERT INTO agent_session_requests(
             id, source_kind, source_id, stream_id, task_id, agent_id, team_id, user_id,
             prompt_mode, payload_json, source_correlation_json, idempotency_key,
             status, attempt_count, retry_after, previous_error, server_session_id,
             created_at, updated_at
         )
         SELECT gen_random_uuid()::text, source_kind, source_id, stream_id, task_id,
                agent_id, team_id, user_id, prompt_mode, payload_json,
                source_correlation_json, idempotency_key || ':retry:' || ($5::integer)::text,
                'pending', $5::integer, $2, $3, coalesce(nullif(server_session_id, ''), session_id),
                $4, $4
         FROM agent_session_requests WHERE id = $1
         ON CONFLICT (source_kind, source_id, idempotency_key) DO NOTHING",
        &[&request, &after, &error, &at, &attempt],
    )?;
    Ok(())
}

fn persist_report(
    tx: &mut Transaction<'_>,
    request: &str,
    mut body: Value,
    at: &str,
    include_attempt: bool,
) -> Result<(), Error> {
    let row = tx.query_one(
        "SELECT coalesce(nullif(server_session_id, ''), nullif(session_id, '')),
                agent_id, task_id, attempt_count, payload_json
         FROM agent_session_requests WHERE id = $1",
        &[&request],
    )?;
    let session_id = row
        .try_get::<_, Option<String>>(0)?
        .filter(|s| !s.is_empty())
        .ok_or(Error::Invalid)?;
    let agent_id: String = row.try_get(1)?;
    let payload = row
        .try_get::<_, Option<&str>>(4)?
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    body["taskId"] = json!(row.try_get::<_, Option<&str>>(2)?);
    body["threadId"] = json!(payload.as_ref().and_then(|p| p["callingThreadId"].as_str()));
    if include_attempt {
        let attempt_count: i32 = row.try_get(3)?;
        if attempt_count < 0 {
            return Err(Error::Invalid);
        }
        body["attempt"] = json!(attempt_count.checked_add(1).ok_or(Error::Invalid)?);
    }
    persist_pending_report(tx, &session_id, &agent_id, &body.to_string(), at)?;
    Ok(())
}

fn cancel_queued_for_server_session(
    tx: &mut Transaction<'_>,
    agent: &str,
    server_session: &str,
    at: &str,
) -> Result<Vec<(String, Option<String>)>, Error> {
    let rows = tx.query(
        "UPDATE agent_session_requests
         SET status = 'cancelled',
             claimed_by = NULL,
             claimed_at = NULL,
             claim_token = NULL,
             claim_expires_at = NULL,
             updated_at = $3
         WHERE agent_id = $1
           AND (server_session_id = $2 OR session_id = $2)
           AND status IN ('pending', 'claimed')
         RETURNING id, server_session_id",
        &[&agent, &server_session, &at],
    )?;
    rows.into_iter()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)))
        .collect()
}

pub fn admit(
    db: &mut Client,
    lease: &Lease,
    tier: &str,
    folder: &str,
    at: &str,
) -> Result<Option<String>, Error> {
    if lease.id.is_empty()
        || lease.token.is_empty()
        || tier.is_empty()
        || folder.is_empty()
        || at.is_empty()
    {
        return Err(Error::Invalid);
    }
    let mut tx = db.transaction()?;
    let at = normalize_timestamp(&mut tx, at)?;
    let Some(meta) = tx.query_opt(
        "SELECT nullif(server_session_id, '') FROM agent_session_requests WHERE id = $1",
        &[&lease.id],
    )?
    else {
        tx.rollback()?;
        return Ok(None);
    };
    if let Some(server_session) = meta.try_get::<_, Option<String>>(0)? {
        lock_server_session(&mut tx, &server_session)?;
    }
    let session: String = tx
        .query_one("SELECT gen_random_uuid()::text", &[])?
        .try_get(0)?;
    if !queue::start(&mut tx, lease, &session, &at)? {
        tx.rollback()?;
        return Ok(None);
    }
    // start() holds the queue lock until commit. A resume and a fresh request can
    // name different streams while sharing the same working folder.
    if tx.query_opt("SELECT FROM sessions WHERE agent_id=$1 AND sandbox_snapshot=$2 AND state='active' LIMIT 1",&[&lease.agent,&folder])?.is_some(){
        tx.execute("UPDATE agent_session_requests SET status='pending',session_id=NULL,
          retry_after=to_char(($2::text::timestamptz+interval '1 second') AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') WHERE id=$1",&[&lease.id,&at])?;
        tx.commit()?;
        return Ok(None);
    }
    let inserted = tx.execute(
        "INSERT INTO sessions(
             id, request_id, agent_id, task_id, source_kind, source_id,
             source_correlation_json, model_tier, started_at, state, sandbox_snapshot
         )
         SELECT session_id, id, agent_id, task_id, source_kind, source_id,
                source_correlation_json, $2, $3, 'active', $4
         FROM agent_session_requests WHERE id = $1",
        &[&lease.id, &tier, &at, &folder],
    )?;
    if inserted != 1 {
        tx.rollback()?;
        return Err(Error::Invalid);
    }
    persist_report(&mut tx, &lease.id, json!({"state": "running"}), &at, true)?;
    tx.commit()?;
    Ok(Some(session))
}

pub enum ResultOfTurn<'a> {
    Completed {
        program_id: &'a str,
        notes: Option<&'a str>,
        tokens: Option<&'a str>,
    },
    Failed(&'a str),
    Stopped,
    Retry {
        after: &'a str,
        error: &'a str,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Running { request: String, session: String },
    Cancelled,
    AlreadyEnded,
}

pub fn stop(db: &mut Client, agent: &str, server_session: &str, at: &str) -> Result<Stop, Error> {
    if agent.is_empty() || server_session.is_empty() || at.is_empty() {
        return Err(Error::Invalid);
    }
    let mut tx = db.transaction()?;
    let at = normalize_timestamp(&mut tx, at)?;
    lock_server_session(&mut tx, server_session)?;

    let result = stop_locked(&mut tx, agent, server_session, &at)?;
    tx.commit()?;
    Ok(result)
}

pub(crate) fn stop_locked(
    tx: &mut Transaction<'_>,
    agent: &str,
    server_session: &str,
    at: &str,
) -> Result<Stop, Error> {
    let cancelled = cancel_queued_for_server_session(tx, agent, server_session, &at)?;

    if let Some(row) = tx.query_opt(
        "UPDATE agent_session_requests
         SET termination_reason = 'user_done',
             termination_requested_at = $3,
             updated_at = $3
         WHERE agent_id = $1
           AND (server_session_id = $2 OR session_id = $2)
           AND status = 'running'
           AND termination_reason IS NULL
         RETURNING id, session_id",
        &[&agent, &server_session, &at],
    )? {
        let result = Stop::Running {
            request: row.try_get(0)?,
            session: row.try_get(1)?,
        };

        return Ok(result);
    }

    if let Some(row) = tx.query_opt(
        "SELECT id, session_id
         FROM agent_session_requests
         WHERE agent_id = $1
           AND (server_session_id = $2 OR session_id = $2)
           AND status = 'running'
         ORDER BY created_at DESC, id DESC
         LIMIT 1",
        &[&agent, &server_session],
    )? {
        let result = Stop::Running {
            request: row.try_get(0)?,
            session: row.try_get(1)?,
        };

        return Ok(result);
    }

    let cancelled_row = cancelled
        .iter()
        .find(|(_, srv)| srv.as_deref() == Some(server_session))
        .or_else(|| cancelled.first());
    if let Some((request_id, _)) = cancelled_row {
        persist_report(
            tx,
            request_id,
            json!({"state": "ended", "outcome": "stopped"}),
            &at,
            false,
        )?;

        return Ok(Stop::Cancelled);
    }

    Ok(Stop::AlreadyEnded)
}

pub fn settle(
    db: &mut Client,
    request: &str,
    session: &str,
    result: ResultOfTurn<'_>,
    at: &str,
) -> Result<bool, Error> {
    if request.is_empty() || session.is_empty() || at.is_empty() {
        return Err(Error::Invalid);
    }
    match result {
        ResultOfTurn::Completed { program_id, .. } if program_id.is_empty() => {
            return Err(Error::Invalid);
        }
        ResultOfTurn::Retry { after, .. } if after.is_empty() => {
            return Err(Error::Invalid);
        }
        _ => {}
    }

    let mut tx = db.transaction()?;
    let at = normalize_timestamp(&mut tx, at)?;
    let normalized_after = match result {
        ResultOfTurn::Retry { after, .. } => Some(normalize_timestamp(&mut tx, after)?),
        _ => None,
    };
    let Some(lookup) = tx.query_opt(
        "SELECT coalesce(nullif(server_session_id, ''), nullif(session_id, ''))
         FROM agent_session_requests WHERE id = $1",
        &[&request],
    )?
    else {
        tx.rollback()?;
        return Ok(false);
    };
    if let Some(server_session) = lookup.try_get::<_, Option<String>>(0)? {
        lock_server_session(&mut tx, &server_session)?;
    }

    let Some(locked) = tx.query_opt(
        "SELECT status, session_id,
                CASE WHEN (termination_reason = 'shutdown' OR (termination_reason IS NULL AND $2))
                      AND EXISTS (SELECT FROM sessions s WHERE s.id = session_id AND s.outcome = 'completed')
                     THEN 'handoff' ELSE termination_reason END,
                attempt_count, agent_id,
                coalesce(nullif(server_session_id, ''), nullif(session_id, ''))
         FROM agent_session_requests WHERE id = $1 FOR UPDATE",
        &[&request, &matches!(result, ResultOfTurn::Stopped)],
    )?
    else {
        tx.rollback()?;
        return Ok(false);
    };
    let status: String = locked.try_get(0)?;
    let locked_session: Option<String> = locked.try_get(1)?;
    if status != "running" || locked_session.as_deref() != Some(session) {
        tx.rollback()?;
        return Ok(false);
    }
    let termination_reason: Option<String> = locked.try_get(2)?;
    let attempt_count: i32 = locked.try_get(3)?;
    if attempt_count < 0 {
        tx.rollback()?;
        return Err(Error::Invalid);
    }
    let agent_id: String = locked.try_get(4)?;
    let server_session = locked
        .try_get::<_, Option<String>>(5)?
        .ok_or(Error::Invalid)?;

    let (
        end,
        state,
        outcome,
        program,
        notes,
        error_code,
        error_message,
        retry,
        cancel_queued,
        mut body,
        fill_handover_notes,
    ) = match termination_reason.as_deref() {
        Some("user_done" | "ownership_lost") => (
            End::Cancelled,
            "stopped",
            "stopped",
            None,
            None,
            None,
            None,
            None,
            true,
            json!({"state": "ended", "outcome": "stopped"}),
            false,
        ),
        Some("user_crashed") => {
            let reason = match result {
                ResultOfTurn::Failed(r) => r,
                ResultOfTurn::Retry { error, .. } => error,
                _ => RUNNER_STOPPED_REASON,
            };
            (
                End::Failed,
                "crashed",
                "crashed",
                None,
                None,
                None,
                Some(reason),
                None,
                false,
                json!({"state": "ended", "outcome": "failed", "failureReason": reason}),
                false,
            )
        }
        Some("shutdown") => {
            let err_msg = match result {
                ResultOfTurn::Failed(r) => Some(r),
                ResultOfTurn::Retry { error, .. } => Some(error),
                _ => None,
            };
            (
                End::Failed,
                "crashed",
                "crashed",
                None,
                None,
                Some("RUNTIME_LOST"),
                err_msg,
                // Continue on the next start. Stopping isn't a fault, so it doesn't use up a try.
                Some((at.as_str(), RUNNER_STOPPED_REASON, attempt_count)),
                false,
                json!({"state": "queued"}),
                false,
            )
        }
        Some("handoff") => {
            let (program_id, notes, tokens) = match result {
                ResultOfTurn::Completed {
                    program_id,
                    notes,
                    tokens,
                } => (Some(program_id), notes, tokens),
                _ => (None, None, None),
            };
            (
                End::Completed,
                "done",
                "completed",
                program_id,
                notes,
                None,
                None,
                None,
                false,
                json!({"state": "ended", "outcome": "completed", "handoverNotes": notes, "tokensJson": tokens}),
                true,
            )
        }
        None => match result {
            ResultOfTurn::Completed {
                program_id,
                notes,
                tokens,
            } => (
                End::Completed,
                "done",
                "completed",
                Some(program_id),
                notes,
                None,
                None,
                None,
                false,
                json!({"state": "ended", "outcome": "completed", "handoverNotes": notes, "tokensJson": tokens}),
                true,
            ),
            ResultOfTurn::Stopped => (
                End::Cancelled,
                "stopped",
                "stopped",
                None,
                None,
                None,
                None,
                None,
                true,
                json!({"state": "ended", "outcome": "stopped"}),
                false,
            ),
            ResultOfTurn::Failed(reason) => (
                End::Failed,
                "crashed",
                "crashed",
                None,
                None,
                None,
                Some(reason),
                None,
                false,
                json!({"state": "ended", "outcome": "failed", "failureReason": reason}),
                false,
            ),
            ResultOfTurn::Retry { error, .. } => (
                End::Failed,
                "crashed",
                "crashed",
                None,
                None,
                None,
                Some(error),
                Some((
                    normalized_after.as_deref().ok_or(Error::Invalid)?,
                    error,
                    attempt_count.checked_add(1).ok_or(Error::Invalid)?,
                )),
                false,
                json!({"state": "queued"}),
                false,
            ),
        },
        Some(_) => {
            tx.rollback()?;
            return Err(Error::Invalid);
        }
    };

    if !queue::finish(&mut tx, request, session, end, &at)? {
        tx.rollback()?;
        return Ok(false);
    }
    if error_code.is_some() || error_message.is_some() {
        tx.execute(
            "UPDATE agent_session_requests
             SET error_code = coalesce($2, error_code),
                 error_message = coalesce($3, error_message)
             WHERE id = $1",
            &[&request, &error_code, &error_message],
        )?;
    }
    let Some(updated_session) = tx.query_opt(
        "UPDATE sessions
         SET state = $3,
             outcome = $4,
             ended_at = $5,
             harness_session_id = coalesce($6, harness_session_id),
             notes = coalesce($7, notes)
         WHERE id = $1 AND request_id = $2 AND state = 'active'
         RETURNING notes",
        &[&session, &request, &state, &outcome, &at, &program, &notes],
    )?
    else {
        tx.rollback()?;
        return Ok(false);
    };
    if fill_handover_notes {
        let persisted_notes: Option<String> = updated_session.try_get(0)?;
        body["handoverNotes"] = json!(persisted_notes);
    }
    if cancel_queued {
        cancel_queued_for_server_session(&mut tx, &agent_id, &server_session, &at)?;
    }
    if let Some((after, error, attempt)) = retry {
        requeue(&mut tx, request, after, error, &at, attempt)?;
    }
    if termination_reason.as_deref() != Some("ownership_lost") {
        persist_report(&mut tx, request, body, &at, true)?;
    }
    tx.commit()?;
    Ok(true)
}

fn recovery_disposition(
    session_state: Option<&str>,
    termination_reason: Option<&str>,
) -> Result<(End, bool, &'static str, &'static str, Option<Value>), Error> {
    if termination_reason == Some("ownership_lost") {
        return Ok((End::Cancelled, false, "stopped", "stopped", None));
    }
    let end = match termination_reason {
        Some("user_done") => End::Cancelled,
        Some("handoff") => End::Completed,
        Some("user_crashed" | "shutdown") => End::Failed,
        None => match session_state {
            Some("done") => End::Completed,
            Some("stopped") => End::Cancelled,
            _ => End::Failed,
        },
        Some(_) => return Err(Error::Invalid),
    };
    let runtime_lost = matches!(termination_reason, None | Some("shutdown"))
        && !matches!(session_state, Some("done" | "stopped"));
    let (sess_state, sess_outcome) = match termination_reason {
        Some("user_done") => ("stopped", "stopped"),
        Some("handoff") => ("done", "completed"),
        _ => ("crashed", "crashed"),
    };
    let report = if matches!(session_state, Some("done" | "stopped" | "crashed")) {
        None
    } else {
        Some(match termination_reason {
            Some("user_done") => json!({"state": "ended", "outcome": "stopped"}),
            Some("handoff") => json!({"state": "ended", "outcome": "completed"}),
            _ => {
                json!({"state": "ended", "outcome": "failed", "failureReason": RUNNER_STOPPED_REASON})
            }
        })
    };
    Ok((end, runtime_lost, sess_state, sess_outcome, report))
}

/// Call only on startup under exclusive profile ownership, before admitting work.
pub fn recover(db: &mut Client, at: &str) -> Result<usize, Error> {
    if at.is_empty() {
        return Err(Error::Invalid);
    }
    let mut tx = db.transaction()?;
    let at = normalize_timestamp(&mut tx, at)?;
    // A crashed runner's agent program can take 3 s to end. Don't start its replacement beside it.
    let after: String = tx
        .query_one(
            "SELECT to_char(($1::text::timestamptz + interval '5 seconds') AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            &[&at],
        )?
        .try_get(0)?;
    let mut recovered = 0usize;

    let running = tx.query(
        "SELECT r.id, r.session_id, s.state,
                CASE WHEN coalesce(r.termination_reason, 'shutdown') = 'shutdown'
                      AND s.outcome = 'completed'
                     THEN 'handoff' ELSE r.termination_reason END,
                r.agent_id,
                coalesce(nullif(r.server_session_id, ''), nullif(r.session_id, '')),
                r.attempt_count
         FROM agent_session_requests r
         LEFT JOIN sessions s ON s.id = r.session_id AND s.request_id = r.id
         WHERE r.status = 'running'
         ORDER BY r.id
         FOR UPDATE OF r",
        &[],
    )?;
    for row in &running {
        let request: &str = row.try_get(0)?;
        let session: &str = row.try_get(1)?;
        let state: Option<&str> = row.try_get(2)?;
        let termination_reason: Option<&str> = row.try_get(3)?;
        let agent_id: &str = row.try_get(4)?;
        let server_session: Option<&str> = row.try_get(5)?;
        let attempt: i32 = row.try_get(6)?;
        let (end, runtime_lost, sess_state, sess_outcome, mut report_body) =
            recovery_disposition(state, termination_reason)?;
        if !queue::finish(&mut tx, request, session, end, &at)? {
            tx.rollback()?;
            return Err(Error::Invalid);
        }
        if runtime_lost {
            tx.execute(
                "UPDATE agent_session_requests SET error_code = 'RUNTIME_LOST' WHERE id = $1",
                &[&request],
            )?;
        }
        if state == Some("active") {
            tx.execute(
                "UPDATE sessions SET state = $3, outcome = $4, ended_at = $5
                 WHERE id = $1 AND request_id = $2 AND state = 'active'",
                &[&session, &request, &sess_state, &sess_outcome, &at],
            )?;
        }
        // Same limit as any crashed run, so work that takes the runner down can't loop forever.
        let next = attempt + i32::from(termination_reason.is_none());
        // A deliberate stop always resumes.
        if runtime_lost
            && state == Some("active")
            && (termination_reason.is_some() || next <= MAX_RETRIES)
        {
            requeue(&mut tx, request, &after, RUNNER_STOPPED_REASON, &at, next)?;
            report_body = Some(json!({"state": "queued"}));
        }
        if termination_reason == Some("user_done")
            && let Some(srv) = server_session
        {
            cancel_queued_for_server_session(&mut tx, agent_id, srv, &at)?;
        }
        if let Some(body) = report_body {
            persist_report(&mut tx, request, body, &at, true)?;
        }
        recovered += 1;
    }

    let claimed = tx.query(
        "SELECT r.id, s.id, s.state, r.termination_reason
         FROM agent_session_requests r
         LEFT JOIN sessions s ON s.request_id = r.id
         WHERE r.status = 'claimed'
         ORDER BY r.id
         FOR UPDATE OF r",
        &[],
    )?;
    for row in &claimed {
        let request: &str = row.try_get(0)?;
        let session_id: Option<&str> = row.try_get(1)?;
        let state: Option<&str> = row.try_get(2)?;
        let termination_reason: Option<&str> = row.try_get(3)?;
        if let Some(session) = session_id {
            let (end, runtime_lost, sess_state, sess_outcome, report_body) =
                recovery_disposition(state, termination_reason)?;
            let status = match end {
                End::Completed => "completed",
                End::Failed => "failed",
                End::Cancelled => "cancelled",
            };
            let error_code = runtime_lost.then_some("RUNTIME_LOST");
            tx.execute(
                "UPDATE agent_session_requests
                 SET status = $2,
                     session_id = coalesce(session_id, $3),
                     error_code = coalesce($4, error_code),
                     claimed_by = NULL,
                     claimed_at = NULL,
                     claim_token = NULL,
                     claim_expires_at = NULL,
                     updated_at = $5
                 WHERE id = $1 AND status = 'claimed'",
                &[&request, &status, &session, &error_code, &at],
            )?;
            if state == Some("active") {
                tx.execute(
                    "UPDATE sessions SET state = $3, outcome = $4, ended_at = $5
                     WHERE id = $1 AND request_id = $2 AND state = 'active'",
                    &[&session, &request, &sess_state, &sess_outcome, &at],
                )?;
            }
            if let Some(body) = report_body {
                persist_report(&mut tx, request, body, &at, true)?;
            }
        } else {
            tx.execute(
                "UPDATE agent_session_requests
                 SET status = 'pending',
                     claimed_by = NULL,
                     claimed_at = NULL,
                     claim_token = NULL,
                     claim_expires_at = NULL,
                     updated_at = $2
                 WHERE id = $1 AND status = 'claimed'",
                &[&request, &at],
            )?;
        }
        recovered += 1;
    }

    let orphan_sessions = tx.execute(
        "UPDATE sessions SET state = 'crashed', outcome = 'crashed', ended_at = $1
         WHERE state = 'active'",
        &[&at],
    )?;
    recovered += usize::try_from(orphan_sessions).unwrap_or(0);

    tx.commit()?;
    Ok(recovered)
}
