use hyperidle_domain::dates::{from_unix_nanos, parse_rfc3339, unix_nanos, utc};
use std::borrow::Cow;
use tokio_postgres::{Error, GenericClient};

pub struct Row {
    pub message_id: String,
    pub thread_id: String,
    pub kind: String,
    pub sender_id: String,
    pub title: String,
    pub created_at: String,
    pub task_id: Option<String>,
    pub reviewer: Option<String>,
}

fn pg_cursor_timestamp(raw: &str) -> Cow<'_, str> {
    let Some((at, offset)) = parse_rfc3339(raw) else {
        return Cow::Borrowed(raw);
    };
    // PostgreSQL reads offsets under 16 hours and years after 0 as they are.
    let local = from_unix_nanos(unix_nanos(at) + i128::from(offset) * 1_000_000_000);
    if (offset / 3600).abs() < 16 && utc(local).year > 0 {
        return Cow::Borrowed(raw);
    }
    let utc = utc(at);
    let (year, era) = if utc.year <= 0 {
        (1 - utc.year, " BC")
    } else {
        (utc.year, "")
    };
    Cow::Owned(format!(
        "{year:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:09}+00{era}",
        utc.month, utc.day, utc.hour, utc.minute, utc.second, utc.nanosecond,
    ))
}

pub async fn batch(
    db: &impl GenericClient,
    actor: &str,
    can_review: bool,
    before: Option<(&str, &str)>,
    limit: i64,
) -> Result<Vec<Row>, Error> {
    let before_at = before.map(|(at, _)| pg_cursor_timestamp(at));
    let before_at_ref = before_at.as_deref();
    let before_id = before.map(|(_, id)| id);
    let rows = db
        .query(
            r#"
            SELECT m.id, m.thread_id, m.type, m.sender_id, fields.title,
                   m.created_at, fields.task_id, fields.reviewer
            FROM messages m
            JOIN threads t ON t.id = m.thread_id
            CROSS JOIN LATERAL (
                SELECT
                    CASE WHEN pg_input_is_valid(m.payload, 'jsonb') THEN m.payload::jsonb END AS payload,
                    CASE WHEN pg_input_is_valid(t.participants, 'jsonb') THEN t.participants::jsonb END AS participants,
                    CASE WHEN pg_input_is_valid(m.created_at, 'timestamptz') THEN m.created_at::timestamptz END AS created_at
            ) parsed
            CROSS JOIN LATERAL (
                SELECT
                    CASE WHEN jsonb_typeof(parsed.payload->'title') = 'string'
                        THEN parsed.payload->>'title' END AS title,
                    CASE WHEN jsonb_typeof(parsed.payload->'reviewer') = 'string'
                        THEN parsed.payload->>'reviewer' END AS reviewer,
                    CASE WHEN jsonb_typeof(parsed.payload->'taskId') = 'string'
                        THEN parsed.payload->>'taskId' END AS task_id
            ) fields
            WHERE t.deleted_at IS NULL
              AND m.deleted_at IS NULL
              AND m.resolved_at IS NULL
              AND m.redacted_at IS NULL
              AND m.sender_id <> $1
              AND parsed.created_at IS NOT NULL
              AND (
                  t.host_kind IN ('document', 'team', 'factory')
                  OR (jsonb_typeof(parsed.participants) = 'array'
                      AND parsed.participants @> jsonb_build_array($1::text))
              )
              AND jsonb_typeof(parsed.payload) = 'object'
              AND parsed.payload->'redacted' IS DISTINCT FROM 'true'::jsonb
              AND fields.title <> ''
              AND (
                  (m.type = 'questionnaire'
                   AND jsonb_typeof(parsed.payload->'question') = 'string'
                   AND jsonb_typeof(parsed.payload->'options') = 'array')
                  OR ($2::boolean AND m.type = 'review'
                      AND jsonb_typeof(parsed.payload->'reasoning') = 'array'
                      AND (parsed.payload->'reviewer' IS NULL OR fields.reviewer = $1)
                      AND NOT EXISTS (
                          SELECT 1
                          FROM messages other
                          CROSS JOIN LATERAL (
                              SELECT
                                  CASE WHEN pg_input_is_valid(other.payload, 'jsonb')
                                      THEN other.payload::jsonb END AS payload,
                                  CASE WHEN pg_input_is_valid(other.created_at, 'timestamptz')
                                      THEN other.created_at::timestamptz END AS created_at
                          ) successor
                          WHERE other.thread_id = m.thread_id
                            AND other.type = 'review'
                            AND other.deleted_at IS NULL
                            AND other.id <> m.id
                            AND (
                                (jsonb_typeof(successor.payload->'previousReviewId') = 'string'
                                 AND successor.payload->>'previousReviewId' = m.id)
                                OR (other.sender_id = m.sender_id
                                    AND other.resolved_at IS NOT NULL
                                    AND successor.created_at > parsed.created_at
                                    AND (CASE WHEN jsonb_typeof(successor.payload->'taskId') = 'string'
                                             THEN successor.payload->>'taskId' END)
                                        IS NOT DISTINCT FROM fields.task_id)
                            )
                      ))
              )
              AND ($3::text IS NULL
                   OR (parsed.created_at, m.id) < ($3::text::timestamptz, $4::text))
            ORDER BY parsed.created_at DESC, m.id DESC
            LIMIT $5
            "#,
            &[&actor, &can_review, &before_at_ref, &before_id, &limit],
        )
        .await?;

    rows.into_iter()
        .map(|row| {
            Ok(Row {
                message_id: row.try_get("id")?,
                thread_id: row.try_get("thread_id")?,
                kind: row.try_get("type")?,
                sender_id: row.try_get("sender_id")?,
                title: row.try_get("title")?,
                created_at: row.try_get("created_at")?,
                task_id: row.try_get("task_id")?,
                reviewer: row.try_get("reviewer")?,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_time_postgres_cannot_read_is_rewritten_in_utc() {
        for (raw, said) in [
            ("2026-01-05T01:10:00Z", None),
            ("2026-01-05T01:10:00+15:59", None),
            ("0001-01-01T00:00:00Z", None),
            ("not a time", None),
            (
                "2026-01-05T01:10:00+16:00",
                Some("2026-01-04 09:10:00.000000000+00"),
            ),
            (
                "2026-01-05T01:10:00.5-23:00",
                Some("2026-01-06 00:10:00.500000000+00"),
            ),
            (
                "0000-06-15T12:00:00Z",
                Some("0001-06-15 12:00:00.000000000+00 BC"),
            ),
            (
                "0000-01-01T00:00:00+23:59",
                Some("0002-12-31 00:01:00.000000000+00 BC"),
            ),
        ] {
            assert_eq!(pg_cursor_timestamp(raw), said.unwrap_or(raw), "{raw}");
        }
    }
}
