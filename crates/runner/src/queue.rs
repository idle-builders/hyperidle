//! Durable run requests. No lease is held across an HTTP or program call.
use postgres::{Client, GenericClient, error::SqlState};
use serde_json::{Value, json};
#[derive(Debug)]
pub enum Error {
    Invalid,
    Database(postgres::Error),
}
impl From<postgres::Error> for Error {
    fn from(e: postgres::Error) -> Self {
        Self::Database(e)
    }
}
type Result<T> = std::result::Result<T, Error>;

fn map_timestamp_err(e: postgres::Error) -> Error {
    if matches!(
        e.code(),
        Some(&SqlState::INVALID_DATETIME_FORMAT | &SqlState::DATETIME_FIELD_OVERFLOW)
    ) {
        Error::Invalid
    } else {
        Error::Database(e)
    }
}

pub fn enqueue(db: &mut impl GenericClient, baked: &Value, key: &str, at: &str) -> Result<String> {
    if !baked.is_object() || key.is_empty() || at.is_empty() {
        return Err(Error::Invalid);
    }
    let required = |field: &str| {
        baked[field]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(Error::Invalid)
    };
    let optional = |field: &str| match baked.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if !s.is_empty() => Ok(Some(s.as_str())),
        _ => Err(Error::Invalid),
    };
    let kind = required("sourceKind")?;
    let mode = match kind {
        "assistant" => "conversation",
        "task" => "task",
        "knowledge" => "knowledge",
        "review_resume" => "resume",
        _ => return Err(Error::Invalid),
    };
    if !baked["sourceCorrelation"].is_object() {
        return Err(Error::Invalid);
    }
    let mut payload = json!({});
    for field in [
        "transcript",
        "contextBundle",
        "agentConfig",
        "callingThreadId",
        "resume",
        "shareRepoOf",
    ] {
        if let Some(v) = baked.get(field).filter(|v| !v.is_null()) {
            payload[field] = v.clone();
        }
    }
    let payload = (payload != json!({})).then(|| payload.to_string());
    let source = required("sourceId")?;
    let row = db
        .query_opt(
            "WITH ts AS (SELECT to_char($12::text::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS now)
 INSERT INTO agent_session_requests(id,source_kind,source_id,stream_id,agent_id,task_id,team_id,user_id,prompt_mode,payload_json,source_correlation_json,idempotency_key,status,created_at,updated_at)
 SELECT gen_random_uuid()::text,$1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,'pending',ts.now,ts.now FROM ts
 ON CONFLICT(source_kind,source_id,idempotency_key) DO NOTHING RETURNING id",
            &[
                &kind,
                &source,
                &required("streamId")?,
                &required("defaultAgentId")?,
                &optional("taskId")?,
                &optional("teamId")?,
                &optional("userId")?,
                &mode,
                &payload,
                &baked["sourceCorrelation"].to_string(),
                &key,
                &at,
            ],
        )
        .map_err(map_timestamp_err)?;
    let row = match row {
        Some(r) => r,
        None => db.query_one(
            "SELECT id FROM agent_session_requests WHERE source_kind=$1 AND source_id=$2 AND idempotency_key=$3",
            &[&kind, &source, &key],
        )?,
    };
    Ok(row.try_get(0)?)
}
pub struct Lease {
    pub id: String,
    pub token: String,
    pub agent: String,
    pub stream: String,
    pub task: Option<String>,
    pub team: Option<String>,
    pub source_kind: String,
    pub source_id: String,
    pub correlation: String,
    pub payload: Value,
    pub attempt: i32,
    pub server_session: Option<String>,
    pub previous_error: Option<String>,
}
/// Takes the oldest request that is due, passing over those that must wait for now.
pub fn claim(
    db: &mut Client,
    worker: &str,
    at: &str,
    lease_ms: i32,
    skip_agents: &[String],
    skip_requests: &[String],
) -> Result<Option<Lease>> {
    if worker.is_empty() || at.is_empty() || lease_ms <= 0 {
        return Err(Error::Invalid);
    }
    let mut tx = db.transaction()?;
    let now: String = tx
        .query_one(
            "SELECT to_char($1::text::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')",
            &[&at],
        )
        .map_err(map_timestamp_err)?
        .try_get(0)?;
    loop {
        let row = tx.query_opt(
            "SELECT q.* FROM agent_session_requests q
 WHERE (q.status='pending' OR (q.status='claimed' AND q.claim_expires_at::timestamptz<$1::text::timestamptz))
 AND (q.retry_after IS NULL OR q.retry_after::timestamptz<=$1::text::timestamptz)
 AND q.agent_id<>ALL($2) AND q.id<>ALL($3)
 ORDER BY q.created_at,q.id LIMIT 1 FOR UPDATE OF q SKIP LOCKED",
            &[&now, &skip_agents, &skip_requests],
        )?;
        let Some(r) = row else {
            tx.commit()?;
            return Ok(None);
        };
        let id: String = r.try_get("id")?;
        let payload = match r.try_get::<_, Option<&str>>("payload_json")? {
            None => json!({}),
            Some(raw) => match serde_json::from_str::<Value>(raw) {
                Ok(v) if v.is_object() => v,
                _ => {
                    tx.execute(
                        "UPDATE agent_session_requests
 SET status='failed',claimed_by=NULL,claimed_at=NULL,claim_token=NULL,claim_expires_at=NULL,
 error_code='INVALID_PAYLOAD',error_message='Malformed payload_json',updated_at=$2
 WHERE id=$1",
                        &[&id, &now],
                    )?;
                    continue;
                }
            },
        };
        let claimed = tx.query_one(
            "UPDATE agent_session_requests
 SET status='claimed',claimed_by=$2,claimed_at=$3,updated_at=$3,
 claim_token=gen_random_uuid()::text,
 claim_expires_at=to_char(($3::text::timestamptz + $4::int * interval '1 millisecond') AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
 WHERE id=$1 RETURNING claim_token",
            &[&id, &worker, &now, &lease_ms],
        )?;
        let lease = Lease {
            id,
            token: claimed.try_get("claim_token")?,
            agent: r.try_get("agent_id")?,
            stream: r.try_get("stream_id")?,
            task: r.try_get("task_id")?,
            team: r.try_get("team_id")?,
            source_kind: r.try_get("source_kind")?,
            source_id: r.try_get("source_id")?,
            correlation: r.try_get("source_correlation_json")?,
            payload,
            attempt: r.try_get("attempt_count")?,
            server_session: r.try_get("server_session_id")?,
            previous_error: r.try_get("previous_error")?,
        };
        tx.commit()?;
        return Ok(Some(lease));
    }
}
pub fn start(db: &mut impl GenericClient, lease: &Lease, session: &str, at: &str) -> Result<bool> {
    if session.is_empty() || at.is_empty() {
        return Err(Error::Invalid);
    }
    Ok(db
        .execute(
            "WITH ts AS MATERIALIZED (
 SELECT to_char($4::text::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS now
)
UPDATE agent_session_requests r
SET status='running',session_id=$3,claimed_by=NULL,claimed_at=NULL,claim_token=NULL,claim_expires_at=NULL,updated_at=ts.now
FROM ts
WHERE r.id=$1 AND r.status='claimed' AND r.claim_token=$2 AND r.claim_expires_at::timestamptz>ts.now::timestamptz",
            &[&lease.id, &lease.token, &session, &at],
        )
        .map_err(map_timestamp_err)?
        == 1)
}
/// Extends a claim that still holds. A lapsed or lost one stays lost.
pub fn renew(db: &mut impl GenericClient, lease: &Lease, lease_ms: i32) -> Result<bool> {
    Ok(db.execute(
        "UPDATE agent_session_requests
 SET claim_expires_at=to_char((clock_timestamp() + $3::int * interval '1 millisecond') AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')
 WHERE id=$1 AND status='claimed' AND claim_token=$2 AND claim_expires_at::timestamptz>clock_timestamp()",
        &[&lease.id, &lease.token, &lease_ms],
    )? == 1)
}
/// Puts a claimed request back to wait.
pub fn release(db: &mut impl GenericClient, lease: &Lease) -> Result<()> {
    db.execute(
        "UPDATE agent_session_requests
 SET status='pending',claimed_by=NULL,claimed_at=NULL,claim_token=NULL,claim_expires_at=NULL
 WHERE id=$1 AND status='claimed' AND claim_token=$2",
        &[&lease.id, &lease.token],
    )?;
    Ok(())
}
pub enum End {
    Completed,
    Failed,
    Cancelled,
}
pub fn finish(
    db: &mut impl GenericClient,
    id: &str,
    session: &str,
    end: End,
    at: &str,
) -> Result<bool> {
    if at.is_empty() {
        return Err(Error::Invalid);
    }
    let state = match end {
        End::Completed => "completed",
        End::Failed => "failed",
        End::Cancelled => "cancelled",
    };
    Ok(db
        .execute(
            "WITH ts AS MATERIALIZED (
 SELECT to_char($4::text::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') AS now
)
UPDATE agent_session_requests r
SET status=$3,claimed_by=NULL,claimed_at=NULL,claim_token=NULL,claim_expires_at=NULL,updated_at=ts.now
FROM ts
WHERE r.id=$1 AND r.status='running' AND r.session_id=$2",
            &[&id, &session, &state, &at],
        )
        .map_err(map_timestamp_err)?
        == 1)
}
