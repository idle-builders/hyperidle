//! Local session state and outbound receipts commit together.
use crate::queue::{self, End, Error, Lease};
use hyperidle_storage::reports::persist_pending_report;
use postgres::{Client, Transaction, error::SqlState};
use serde_json::{Value, json};

const SESSION_LOCK_NAMESPACE: i32 = 106_516;
const FOLDER_LOCK_NAMESPACE: i32 = 106_518;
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

fn lock_folder(tx: &mut Transaction<'_>, agent: &str, folder: &str) -> Result<(), Error> {
    tx.query_one(
        "SELECT pg_advisory_xact_lock($1, hashtext(COALESCE(current_schema(), '') || ':' || $2 || ':' || $3))",
        &[&FOLDER_LOCK_NAMESPACE, &agent, &folder],
    )?;
    Ok(())
}

/// Put the same work back in the queue as a new request.
fn requeue(
    tx: &mut Transaction<'_>,
    request: &str,
    after: &str,
    previous_error: Option<&str>,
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
        &[&request, &after, &previous_error, &at, &attempt],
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

/// The first time a request has to wait, the server hears that its session is queued. The
/// id named there is kept for the run.
fn report_waiting(tx: &mut Transaction<'_>, request: &str, at: &str) -> Result<(), Error> {
    let first = tx.execute(
        "UPDATE agent_session_requests SET server_session_id=gen_random_uuid()::text
         WHERE id=$1 AND coalesce(server_session_id,'')=''",
        &[&request],
    )?;
    if first == 1 {
        persist_report(tx, request, json!({"state": "queued"}), at, false)?;
    }
    Ok(())
}

/// Every program that could take the run is busy: it goes back to wait.
pub fn wait(db: &mut Client, lease: &Lease, at: &str) -> Result<(), Error> {
    let mut tx = db.transaction()?;
    let at = normalize_timestamp(&mut tx, at)?;
    queue::release(&mut tx, lease)?;
    report_waiting(&mut tx, &lease.id, &at)?;
    tx.commit()?;
    Ok(())
}

/// The run can't start and trying again would not help.
pub fn refuse(
    db: &mut Client,
    lease: &Lease,
    name: &str,
    reason: &str,
    at: &str,
) -> Result<(), Error> {
    let mut tx = db.transaction()?;
    let at = normalize_timestamp(&mut tx, at)?;
    let failed = tx.execute(
        "UPDATE agent_session_requests
         SET status='failed',claimed_by=NULL,claimed_at=NULL,claim_token=NULL,claim_expires_at=NULL,
             error_code=$3,error_message=$4,updated_at=$5
         WHERE id=$1 AND status='claimed' AND claim_token=$2",
        &[&lease.id, &lease.token, &name, &reason, &at],
    )?;
    if failed == 1 {
        report_waiting(&mut tx, &lease.id, &at)?;
        tx.execute(
            "INSERT INTO sessions(
                 id, request_id, agent_id, task_id, source_kind, source_id,
                 source_correlation_json, model_tier, started_at, ended_at, state, outcome
             )
             SELECT coalesce(
                        CASE WHEN r.server_session_id <> ''
                              AND NOT EXISTS (SELECT FROM sessions s WHERE s.id = r.server_session_id)
                             THEN r.server_session_id END,
                        gen_random_uuid()::text),
                    r.id, r.agent_id, r.task_id, r.source_kind, r.source_id,
                    r.source_correlation_json, 'default', $2, $2, 'crashed', 'crashed'
             FROM agent_session_requests r
             WHERE r.id = $1
             ON CONFLICT (request_id) DO NOTHING",
            &[&lease.id, &at],
        )?;
        let ended = json!({"state": "ended", "outcome": "failed", "failureReason": reason});
        persist_report(&mut tx, &lease.id, ended, &at, true)?;
    }
    tx.commit()?;
    Ok(())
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
    lock_folder(&mut tx, &lease.agent, folder)?;
    // A request that waited keeps the session id the server was told.
    let session: String = tx
        .query_one(
            "SELECT coalesce(
                 (SELECT server_session_id FROM agent_session_requests r
                  WHERE r.id=$1 AND server_session_id<>''
                    AND NOT EXISTS (SELECT FROM sessions s WHERE s.id=r.server_session_id)),
                 gen_random_uuid()::text)",
            &[&lease.id],
        )?
        .try_get(0)?;
    if !queue::start(&mut tx, lease, &session, &at)? {
        tx.rollback()?;
        return Ok(None);
    }
    // A resume and a fresh request can name different streams while sharing a working folder.
    if tx.query_opt("SELECT FROM sessions WHERE agent_id=$1 AND sandbox_snapshot=$2 AND state='active' LIMIT 1",&[&lease.agent,&folder])?.is_some(){
        tx.execute("UPDATE agent_session_requests SET status='pending',session_id=NULL WHERE id=$1",&[&lease.id])?;
        report_waiting(&mut tx, &lease.id, &at)?;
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
        tokens: Option<&'a str>,
    },
    Failed {
        reason: &'a str,
        error: Option<&'a str>,
        tokens: Option<&'a str>,
    },
    Stopped {
        tokens: Option<&'a str>,
    },
    Retry {
        after: &'a str,
        error: &'a str,
        /// Keep `error` as `previous_error` so the same error twice gives up.
        remember: bool,
        tokens: Option<&'a str>,
    },
}

impl<'a> ResultOfTurn<'a> {
    fn tokens(&self) -> Option<&'a str> {
        match *self {
            Self::Completed { tokens, .. }
            | Self::Failed { tokens, .. }
            | Self::Stopped { tokens }
            | Self::Retry { tokens, .. } => tokens,
        }
    }
}

struct Settlement<'a> {
    end: End,
    state: &'static str,
    outcome: &'static str,
    program: Option<&'a str>,
    error_code: Option<&'static str>,
    error_message: Option<&'a str>,
    retry: Option<(&'a str, Option<&'a str>, i32)>,
    cancel_queued: bool,
    body: Value,
    fill_handover_notes: bool,
}

impl<'a> Settlement<'a> {
    fn ended(end: End, state: &'static str, outcome: &'static str, body: Value) -> Self {
        Self {
            end,
            state,
            outcome,
            program: None,
            error_code: None,
            error_message: None,
            retry: None,
            cancel_queued: false,
            body,
            fill_handover_notes: false,
        }
    }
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
    notes: Option<&str>,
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
                CASE WHEN termination_reason IS NULL AND $2
                      AND EXISTS (SELECT FROM sessions s WHERE s.id = session_id AND s.outcome = 'completed')
                     THEN 'handoff' ELSE termination_reason END,
                attempt_count, agent_id,
                coalesce(nullif(server_session_id, ''), nullif(session_id, ''))
         FROM agent_session_requests WHERE id = $1 FOR UPDATE",
        &[&request, &matches!(result, ResultOfTurn::Stopped { .. })],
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

    let tokens = result.tokens();
    let mut plan = match termination_reason.as_deref() {
        Some("user_done" | "ownership_lost") => Settlement {
            cancel_queued: true,
            fill_handover_notes: true,
            ..Settlement::ended(
                End::Cancelled,
                "stopped",
                "stopped",
                json!({"state": "ended", "outcome": "stopped"}),
            )
        },
        Some("user_crashed") => {
            let (reason, error) = match result {
                ResultOfTurn::Failed { reason, error, .. } => (reason, error.or(Some(reason))),
                ResultOfTurn::Retry { error, .. } => (error, Some(error)),
                _ => (RUNNER_STOPPED_REASON, Some(RUNNER_STOPPED_REASON)),
            };
            Settlement {
                error_message: error,
                ..Settlement::ended(
                    End::Failed,
                    "crashed",
                    "crashed",
                    json!({"state": "ended", "outcome": "failed", "failureReason": reason}),
                )
            }
        }
        Some("shutdown") => Settlement {
            error_code: Some("RUNTIME_LOST"),
            fill_handover_notes: true,
            ..Settlement::ended(
                End::Failed,
                "stopped",
                "stopped",
                json!({"state": "ended", "outcome": "stopped"}),
            )
        },
        Some("handoff") => {
            let program = match result {
                ResultOfTurn::Completed { program_id, .. } => Some(program_id),
                _ => None,
            };
            Settlement {
                program,
                fill_handover_notes: true,
                ..Settlement::ended(
                    End::Completed,
                    "done",
                    "completed",
                    json!({"state": "ended", "outcome": "completed", "tokensJson": tokens}),
                )
            }
        }
        None => match result {
            ResultOfTurn::Completed { program_id, tokens } => Settlement {
                program: Some(program_id),
                fill_handover_notes: true,
                ..Settlement::ended(
                    End::Completed,
                    "done",
                    "completed",
                    json!({"state": "ended", "outcome": "completed", "tokensJson": tokens}),
                )
            },
            ResultOfTurn::Stopped { .. } => Settlement {
                cancel_queued: true,
                fill_handover_notes: true,
                ..Settlement::ended(
                    End::Cancelled,
                    "stopped",
                    "stopped",
                    json!({"state": "ended", "outcome": "stopped"}),
                )
            },
            ResultOfTurn::Failed { reason, error, .. } => Settlement {
                error_message: error,
                ..Settlement::ended(
                    End::Failed,
                    "crashed",
                    "crashed",
                    json!({"state": "ended", "outcome": "failed", "failureReason": reason}),
                )
            },
            ResultOfTurn::Retry {
                error, remember, ..
            } => Settlement {
                error_message: Some(error),
                retry: Some((
                    normalized_after.as_deref().ok_or(Error::Invalid)?,
                    (remember && !error.is_empty()).then_some(error),
                    attempt_count.checked_add(1).ok_or(Error::Invalid)?,
                )),
                ..Settlement::ended(
                    End::Failed,
                    "crashed",
                    "crashed",
                    json!({"state": "queued"}),
                )
            },
        },
        Some(_) => {
            tx.rollback()?;
            return Err(Error::Invalid);
        }
    };
    if let Some(tokens) = tokens {
        plan.body["tokensJson"] = json!(tokens);
    }

    if !queue::finish(&mut tx, request, session, plan.end, &at)? {
        tx.rollback()?;
        return Ok(false);
    }
    if plan.error_code.is_some() || plan.error_message.is_some() {
        tx.execute(
            "UPDATE agent_session_requests
             SET error_code = coalesce($2, error_code),
                 error_message = coalesce($3, error_message)
             WHERE id = $1",
            &[&request, &plan.error_code, &plan.error_message],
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
        &[
            &session,
            &request,
            &plan.state,
            &plan.outcome,
            &at,
            &plan.program,
            &notes,
        ],
    )?
    else {
        tx.rollback()?;
        return Ok(false);
    };
    if plan.fill_handover_notes {
        let persisted_notes: Option<String> = updated_session.try_get(0)?;
        plan.body["handoverNotes"] = json!(persisted_notes);
    }
    if plan.cancel_queued {
        cancel_queued_for_server_session(&mut tx, &agent_id, &server_session, &at)?;
    }
    if let Some((after, previous_error, attempt)) = plan.retry {
        requeue(&mut tx, request, after, previous_error, &at, attempt)?;
    }
    if termination_reason.as_deref() != Some("ownership_lost") {
        persist_report(&mut tx, request, plan.body, &at, true)?;
    }
    tx.commit()?;
    Ok(true)
}

struct Recovery {
    end: End,
    error_code: Option<&'static str>,
    report: Option<Value>,
}

fn recovery_disposition(
    session_state: Option<&str>,
    termination_reason: Option<&str>,
) -> Result<Recovery, Error> {
    if termination_reason == Some("ownership_lost") {
        return Ok(Recovery {
            end: End::Cancelled,
            error_code: None,
            report: None,
        });
    }
    let end = match termination_reason {
        Some("user_done") => End::Cancelled,
        Some("handoff") => End::Completed,
        Some("user_crashed" | "shutdown") => End::Failed,
        None => match session_state {
            Some("done") => End::Completed,
            _ => End::Failed,
        },
        Some(_) => return Err(Error::Invalid),
    };
    let error_code = (matches!(termination_reason, None | Some("shutdown"))
        && session_state != Some("done"))
    .then_some("RUNTIME_LOST");
    let report = (!matches!(session_state, Some("done" | "crashed"))).then(|| {
        if termination_reason == Some("handoff") {
            json!({"state": "ended", "outcome": "completed"})
        } else {
            json!({"state": "ended", "outcome": "failed", "failureReason": RUNNER_STOPPED_REASON})
        }
    });
    Ok(Recovery {
        end,
        error_code,
        report,
    })
}

/// Ends the session of a run the runner did not see end.
fn close_interrupted(
    tx: &mut Transaction<'_>,
    request: &str,
    session: &str,
    termination_reason: Option<&str>,
    at: &str,
) -> Result<(), Error> {
    let (state, outcome) = match termination_reason {
        Some("handoff") => ("done", "completed"),
        Some("ownership_lost") => ("stopped", "stopped"),
        _ => ("crashed", "crashed"),
    };
    tx.execute(
        "UPDATE sessions SET state = $3, outcome = $4, ended_at = $5
         WHERE id = $1 AND request_id = $2 AND state = 'active'",
        &[&session, &request, &state, &outcome, &at],
    )?;
    Ok(())
}

/// Call only on startup under exclusive profile ownership, before admitting work.
pub fn recover(db: &mut Client, at: &str) -> Result<usize, Error> {
    if at.is_empty() {
        return Err(Error::Invalid);
    }
    let mut tx = db.transaction()?;
    let at = normalize_timestamp(&mut tx, at)?;
    let mut recovered = 0usize;

    let running = tx.query(
        "SELECT r.id, r.session_id, s.state, r.termination_reason, r.agent_id,
                coalesce(nullif(r.server_session_id, ''), nullif(r.session_id, ''))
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
        let rec = recovery_disposition(state, termination_reason)?;
        if !queue::finish(&mut tx, request, session, rec.end, &at)? {
            tx.rollback()?;
            return Err(Error::Invalid);
        }
        if let Some(code) = rec.error_code {
            tx.execute(
                "UPDATE agent_session_requests SET error_code = $2 WHERE id = $1",
                &[&request, &code],
            )?;
        }
        close_interrupted(&mut tx, request, session, termination_reason, &at)?;
        if termination_reason == Some("user_done")
            && let Some(srv) = server_session
        {
            cancel_queued_for_server_session(&mut tx, agent_id, srv, &at)?;
        }
        if let Some(body) = rec.report {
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
            let rec = recovery_disposition(state, termination_reason)?;
            let status = match rec.end {
                End::Completed => "completed",
                End::Failed => "failed",
                End::Cancelled => "cancelled",
            };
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
                &[&request, &status, &session, &rec.error_code, &at],
            )?;
            close_interrupted(&mut tx, request, session, termination_reason, &at)?;
            if let Some(body) = rec.report {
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
