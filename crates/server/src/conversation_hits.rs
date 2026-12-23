use serde_json::Value;
use tokio_postgres::{Error, GenericClient};

pub async fn candidates(
    db: &impl GenericClient,
    actor: &str,
    query: &str,
    after: Option<&Value>,
) -> Result<Vec<Value>, Error> {
    page(db, actor, query, after, Mode::Threads).await
}

#[derive(PartialEq, Clone, Copy)]
pub enum Mode {
    Threads,
    Find,
    Apps,
}

const MEMBER_CHECK: &str = r#"jsonb_typeof(title.members) = 'array'
    AND NOT jsonb_path_exists(title.members, '$[*] ? (@.type() != "string" || @ == "")')
    AND title.members @> $1::text::jsonb"#;

const MESSAGE_DISPLAY: &str = r#"
    SELECT m.id, m.created_at, display.*
    FROM messages AS m
    CROSS JOIN LATERAL (
        SELECT CASE WHEN pg_input_is_valid(m.payload, 'jsonb')
                    THEN m.payload::jsonb END AS payload
    ) AS parsed
    CROSS JOIN LATERAL (
        SELECT CASE m.type
            WHEN 'plain' THEN payload->>'text'
            WHEN 'questionnaire' THEN payload->>'question'
            WHEN 'answer' THEN coalesce(nullif(payload->>'option', ''), payload->>'text')
            WHEN 'review' THEN payload->>'title'
            WHEN 'verdict' THEN payload->>'note'
        END AS display_text,
        CASE WHEN m.type = 'questionnaire' THEN payload->>'title' END AS subtitle,
        coalesce(m.type = 'plain' AND parsed.payload->>'format' = 'html', false) AS html
        FROM (
            SELECT jsonb_object_agg(key, value) AS payload
            FROM jsonb_each(CASE WHEN jsonb_typeof(parsed.payload) = 'object'
                                 THEN parsed.payload END)
            WHERE jsonb_typeof(value) = 'string'
        ) AS strings
    ) AS display
    WHERE m.thread_id = t.id
      AND m.deleted_at IS NULL AND m.redacted_at IS NULL
      AND parsed.payload->'redacted' IS DISTINCT FROM 'true'::jsonb
      AND ((display.html AND display.display_text ILIKE $3 ESCAPE '\')
        OR (NOT display.html AND (display.display_text ILIKE $2 ESCAPE '\'
                                OR display.subtitle ILIKE $2 ESCAPE '\')))
"#;

pub async fn page(
    db: &impl GenericClient,
    actor: &str,
    query: &str,
    after: Option<&Value>,
    mode: Mode,
) -> Result<Vec<Value>, Error> {
    let mut pattern = String::from("%");
    for ch in query.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');

    // Match the first longest ASCII word. Decoded app metadata is checked by the caller.
    let mut longest = "";
    for word in query.split(|ch: char| !ch.is_ascii_alphanumeric()) {
        if word.len() > longest.len() {
            longest = word;
        }
    }
    let app_pattern = format!("%{longest}%");
    let actor = serde_json::json!([actor]).to_string();
    let cursor = |key: &str| after.and_then(|row| row.get(key)).and_then(Value::as_str);

    let rows = match mode {
        Mode::Threads => {
            let sql = format!(
                r#"
                SELECT json_build_object(
                    'id', t.id, 'hostKind', t.host_kind, 'hostId', t.host_id,
                    'lastActiveAt', t.last_active_at, 'participants', t.participants,
                    'messageId', m.id, 'messageAt', m.created_at,
                    'text', m.display_text, 'subtitle', m.subtitle,
                    'html', coalesce(m.html, false), 'titleMatch', title.matches
                )::text
                FROM threads AS t
                CROSS JOIN LATERAL (
                    SELECT CASE WHEN pg_input_is_valid(t.participants, 'jsonb')
                                THEN t.participants::jsonb END AS members,
                           coalesce(t.title ILIKE $2 ESCAPE '\', false) AS matches
                ) AS title
                LEFT JOIN LATERAL ({MESSAGE_DISPLAY}) AS m ON {MEMBER_CHECK}
                WHERE t.deleted_at IS NULL
                  AND (title.matches OR m.id IS NOT NULL)
                  AND ($4::text IS NULL OR (t.last_active_at, t.id) < ($4, $5)
                    OR (t.id = $5 AND $6::text IS NOT NULL AND $7::text IS NOT NULL
                        AND (m.created_at, m.id) > ($6, $7)))
                ORDER BY t.last_active_at DESC, t.id DESC, m.created_at, m.id
                LIMIT 50
                "#
            );
            db.query(
                &sql,
                &[
                    &actor,
                    &pattern,
                    &app_pattern,
                    &cursor("lastActiveAt"),
                    &cursor("id"),
                    &cursor("messageAt"),
                    &cursor("messageId"),
                ],
            )
            .await?
        }
        Mode::Find => {
            let sql = format!(
                r#"
                SELECT json_build_object(
                    'id', t.id, 'title', t.title, 'hostKind', t.host_kind, 'hostId', t.host_id,
                    'lastActiveAt', t.last_active_at, 'participants', t.participants,
                    'messageId', m.id, 'messageAt', m.created_at,
                    'text', m.display_text, 'subtitle', m.subtitle,
                    'html', coalesce(m.html, false), 'titleMatch', title.matches
                )::text
                FROM threads AS t
                CROSS JOIN LATERAL (
                    SELECT CASE WHEN pg_input_is_valid(t.participants, 'jsonb')
                                THEN t.participants::jsonb END AS members,
                           coalesce(t.title ILIKE $2 ESCAPE '\', false) AS matches
                ) AS title
                LEFT JOIN LATERAL ({MESSAGE_DISPLAY}) AS m ON true
                WHERE t.deleted_at IS NULL
                  AND {MEMBER_CHECK}
                  AND (title.matches OR m.id IS NOT NULL)
                  AND ($4::text IS NULL
                    OR t.last_active_at < $4
                    OR (t.last_active_at = $4 AND t.id > $5)
                    OR (t.id = $5 AND $6::text IS NOT NULL AND $7::text IS NOT NULL
                        AND (m.created_at, m.id) > ($6, $7)))
                ORDER BY t.last_active_at DESC, t.id ASC, m.created_at, m.id
                LIMIT 50
                "#
            );
            db.query(
                &sql,
                &[
                    &actor,
                    &pattern,
                    &app_pattern,
                    &cursor("lastActiveAt"),
                    &cursor("id"),
                    &cursor("messageAt"),
                    &cursor("messageId"),
                ],
            )
            .await?
        }
        Mode::Apps => {
            let sql = format!(
                r#"
                SELECT json_build_object(
                    'id', t.id, 'messageId', m.id, 'messageAt', m.created_at,
                    'text', m.text, 'html', true
                )::text
                FROM threads AS t
                CROSS JOIN LATERAL (
                    SELECT CASE WHEN pg_input_is_valid(t.participants, 'jsonb')
                                THEN t.participants::jsonb END AS members
                ) AS title
                JOIN LATERAL (
                    SELECT m.id, m.created_at, parsed.payload->>'text' AS text
                    FROM messages AS m
                    CROSS JOIN LATERAL (
                        SELECT CASE WHEN pg_input_is_valid(m.payload, 'jsonb')
                                    THEN m.payload::jsonb END AS payload
                    ) AS parsed
                    WHERE m.thread_id = t.id
                      AND m.deleted_at IS NULL AND m.redacted_at IS NULL
                      AND m.type = 'plain'
                      AND jsonb_typeof(parsed.payload) = 'object'
                      AND parsed.payload->'redacted' IS DISTINCT FROM 'true'::jsonb
                      AND parsed.payload->>'format' = 'html'
                      AND jsonb_typeof(parsed.payload->'text') = 'string'
                      AND parsed.payload->>'text' ILIKE $2 ESCAPE '\'
                ) AS m ON true
                WHERE t.deleted_at IS NULL
                  AND {MEMBER_CHECK}
                  AND ($3::text IS NULL
                    OR m.created_at < $3
                    OR (m.created_at = $3 AND m.id > $4))
                ORDER BY m.created_at DESC, m.id ASC
                LIMIT 50
                "#
            );
            db.query(
                &sql,
                &[
                    &actor,
                    &app_pattern,
                    &cursor("messageAt"),
                    &cursor("messageId"),
                ],
            )
            .await?
        }
    };

    rows.iter()
        .map(|row| {
            let json: &str = row.try_get(0)?;
            Ok(serde_json::from_str(json).expect("PostgreSQL generated valid JSON"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn literal_matches_respect_membership_redaction_and_cursor() {
        let (db, connection) = tokio_postgres::connect(
            &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
            tokio_postgres::NoTls,
        )
        .await
        .unwrap();
        tokio::spawn(connection);
        db.batch_execute(
            r#"SET search_path = pg_temp;
            CREATE TEMP TABLE threads (id text, host_kind text, host_id text,
              last_active_at text, participants text, title text, deleted_at text);
            CREATE TEMP TABLE messages (id text, thread_id text, created_at text,
              type text, payload text, deleted_at text, redacted_at text);
            INSERT INTO threads VALUES
              ('z','document','host','2','["other"]','100%_',NULL),
              ('y','document','host','2','["actor"]',NULL,NULL),
              ('x','document','host','2','["actor",1]',NULL,NULL),
              ('w','document','host','2','malformed',NULL,NULL);
            INSERT INTO messages VALUES
              ('a','y','1','plain','{"text":"100%_"}',NULL,NULL),
              ('b','y','1','questionnaire','{"title":"100%_","question":"Which?"}',NULL,NULL),
              ('c','y','2','plain','{"text":"100%_","redacted":true}',NULL,NULL),
              ('d','y','2','plain','{"text":"100%_"}',NULL,'2'),
              ('e','y','2','plain','{"text":"100ab"}',NULL,NULL),
              ('f','y','2','plain','{"text":"100%_"}','2',NULL),
              ('g','x','1','plain','{"text":"100%_"}',NULL,NULL),
              ('h','w','1','plain','{"text":"100%_"}',NULL,NULL),
              ('i','z','1','plain','{"text":"100%_"}',NULL,NULL),
              ('j','y','2','plain','{"text":"\u0000"}',NULL,NULL),
              ('k','y','2','plain','{"text":"<title>Résumé 100</title>","format":"html"}',NULL,NULL);
            "#,
        )
        .await
        .unwrap();

        let hits = candidates(&db, "actor", "100%_", None).await.unwrap();
        assert_eq!(hits.len(), 4);
        assert_eq!(
            hits[0],
            serde_json::json!({
                "id": "z", "hostKind": "document", "hostId": "host", "lastActiveAt": "2",
                "participants": "[\"other\"]", "messageId": null, "messageAt": null,
                "text": null, "subtitle": null, "html": false, "titleMatch": true
            })
        );
        assert_eq!(hits[1]["messageId"], "a");
        assert_eq!(hits[2]["messageId"], "b");
        assert_eq!(hits[2]["text"], "Which?");
        assert_eq!(hits[2]["subtitle"], "100%_");
        assert_eq!(hits[3]["messageId"], "k");
        assert_eq!(hits[3]["html"], true);
        assert_eq!(
            candidates(&db, "actor", "100%_", Some(&hits[1]))
                .await
                .unwrap(),
            hits[2..]
        );
        let mut skip_thread = hits[1].clone();
        skip_thread["messageId"] = Value::Null;
        assert!(
            candidates(&db, "actor", "100%_", Some(&skip_thread))
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn backslash_literals_private_participants_redaction_and_cursor_ties() {
        let (db, connection) = tokio_postgres::connect(
            &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
            tokio_postgres::NoTls,
        )
        .await
        .unwrap();
        tokio::spawn(connection);
        db.batch_execute(
            r#"SET search_path = pg_temp;
            CREATE TEMP TABLE threads (id text, host_kind text, host_id text,
              last_active_at text, participants text, title text, deleted_at text);
            CREATE TEMP TABLE messages (id text, thread_id text, created_at text,
              type text, payload text, deleted_at text, redacted_at text);
            INSERT INTO threads VALUES
              ('t_del',   'user',     'u1', '9', '["actor"]',       '50%_\slash', '2026'),
              ('t_nm',    'document', 'd1', '5', '["other"]',       '50%_\slash', NULL),
              ('t_empty', 'user',     'u1', '5', '["actor",""]',    NULL,         NULL),
              ('t_tie_b', 'team',     'tm', '5', '["actor"]',       '50%_\slash', NULL),
              ('t_tie_a', 'team',     'tm', '5', '["actor"]',       NULL,         NULL);
            INSERT INTO messages VALUES
              ('nm1', 't_nm',    '1', 'plain',  '{"text":"50%_\\slash"}', NULL, NULL),
              ('nm2', 't_nm',    '2', 'plain',  '{"text":"50%_\\slash"}', NULL, NULL),
              ('em1', 't_empty', '1', 'plain',  '{"text":"50%_\\slash"}', NULL, NULL),
              ('dl1', 't_del',   '1', 'plain',  '{"text":"50%_\\slash"}', NULL, NULL),
              ('b01', 't_tie_b', '1', 'answer', '{"option":"","text":"50%_\\slash"}', NULL, NULL),
              ('b02', 't_tie_b', '1', 'answer', '{"option":"picked","text":"50%_\\slash"}', NULL, NULL),
              ('b03', 't_tie_b', '1', 'review', '{"title":"50%_\\slash","format":"html"}', NULL, NULL),
              ('b04', 't_tie_b', '1', 'verdict','{"note":"50%_\\slash"}', NULL, NULL),
              ('b05', 't_tie_b', '1', 'huddle', '{"text":"50%_\\slash"}', NULL, NULL),
              ('b06', 't_tie_b', '2', 'plain',  '{"text":"50xx\\slash"}', NULL, NULL),
              ('b07', 't_tie_b', '2', 'plain',  '{"text":"50%_\\slash","redacted":"true"}', NULL, NULL),
              ('b08', 't_tie_b', '2', 'plain',  '{"format":"html","text":"<title>slash</title>","redacted":true}', NULL, NULL),
              ('b09', 't_tie_b', '2', 'plain',  '{"format":"html","text":"<title>slash</title>"}', NULL, NULL),
              ('a01', 't_tie_a', '1', 'plain',  '{"text":"50%_\\slash"}', NULL, NULL),
              ('a02', 't_tie_a', '1', 'plain',  '{"text":"50%_\\slash"}', NULL, NULL);
            "#,
        )
        .await
        .unwrap();

        let hits = candidates(&db, "actor", r"50%_\slash", None).await.unwrap();
        let pairs: Vec<_> = hits
            .iter()
            .map(|r| {
                (
                    r["id"].as_str(),
                    r["messageId"].as_str(),
                    r["html"].as_bool(),
                )
            })
            .collect();
        assert_eq!(
            pairs,
            vec![
                (Some("t_tie_b"), Some("b01"), Some(false)),
                (Some("t_tie_b"), Some("b03"), Some(false)),
                (Some("t_tie_b"), Some("b04"), Some(false)),
                (Some("t_tie_b"), Some("b07"), Some(false)),
                (Some("t_tie_b"), Some("b09"), Some(true)),
                (Some("t_tie_a"), Some("a01"), Some(false)),
                (Some("t_tie_a"), Some("a02"), Some(false)),
                (Some("t_nm"), None, Some(false)),
            ]
        );
        // Same-timestamp message tie cursor advances to b03 within t_tie_b.
        assert_eq!(
            candidates(&db, "actor", r"50%_\slash", Some(&hits[0]))
                .await
                .unwrap(),
            hits[1..]
        );
        // Skipping t_tie_b with messageId=null (while messageAt remains set) lands on same-last_active_at tie t_tie_a.
        let mut skip_b = hits[0].clone();
        skip_b["messageId"] = Value::Null;
        assert_eq!(
            candidates(&db, "actor", r"50%_\slash", Some(&skip_b))
                .await
                .unwrap(),
            hits[5..]
        );
        // Ending on last message of t_tie_b does not re-emit a title-only row for t_tie_b.
        assert_eq!(
            candidates(&db, "actor", r"50%_\slash", Some(&hits[4]))
                .await
                .unwrap(),
            hits[5..]
        );
        // Same-last_active_at tie advances from t_tie_a to title-only non-member t_nm without leaking nm1/nm2.
        assert_eq!(
            candidates(&db, "actor", r"50%_\slash", Some(&hits[6]))
                .await
                .unwrap(),
            hits[7..]
        );
        assert_eq!(hits[7]["titleMatch"], true);
        assert_eq!(hits[7]["text"], Value::Null);
    }

    #[tokio::test]
    #[ignore = "requires HYPERIDLE_TEST_PG"]
    async fn find_and_apps_modes_respect_ordering_membership_and_cursors() {
        let (db, connection) = tokio_postgres::connect(
            &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
            tokio_postgres::NoTls,
        )
        .await
        .unwrap();
        tokio::spawn(connection);
        db.batch_execute(
            r#"SET search_path = pg_temp;
            CREATE TEMP TABLE threads (id text, host_kind text, host_id text,
              last_active_at text, participants text, title text, deleted_at text);
            CREATE TEMP TABLE messages (id text, thread_id text, created_at text,
              type text, payload text, deleted_at text, redacted_at text);
            INSERT INTO threads VALUES
              ('t_a', 'team', 'tm', '5', '["actor"]', 'token', NULL),
              ('t_b', 'team', 'tm', '5', '["actor"]', 'token', NULL),
              ('t_nm', 'team', 'tm', '6', '["other"]', 'token', NULL);
            INSERT INTO messages VALUES
              ('a1', 't_a', '1', 'plain', '{"text":"token"}', NULL, NULL),
              ('a2', 't_a', '2', 'plain', '{"text":"token"}', NULL, NULL),
              ('b1', 't_b', '1', 'plain', '{"format":"html","text":"<title>token b1</title>"}', NULL, NULL),
              ('b2', 't_b', '2', 'plain', '{"format":"html","text":"<title>token b2</title>"}', NULL, NULL),
              ('b3', 't_b', '2', 'plain', '{"format":"html","text":"<title>token b3</title>"}', NULL, NULL),
              ('n1', 't_nm', '3', 'plain', '{"format":"html","text":"<title>token nm</title>"}', NULL, NULL);
            "#,
        )
        .await
        .unwrap();

        let find = page(&db, "actor", "token", None, Mode::Find).await.unwrap();
        let find_pairs: Vec<_> = find
            .iter()
            .map(|r| (r["id"].as_str(), r["messageId"].as_str()))
            .collect();
        // Find orders tied last_active_at by t.id ASC and excludes non-member t_nm.
        assert_eq!(
            find_pairs,
            vec![
                (Some("t_a"), Some("a1")),
                (Some("t_a"), Some("a2")),
                (Some("t_b"), Some("b1")),
                (Some("t_b"), Some("b2")),
                (Some("t_b"), Some("b3")),
            ]
        );
        // Skipping t_a with messageId=null (while messageAt="1") skips a2 (created_at="2") too.
        let mut skip_a = find[0].clone();
        skip_a["messageId"] = Value::Null;
        assert_eq!(
            page(&db, "actor", "token", Some(&skip_a), Mode::Find)
                .await
                .unwrap(),
            find[2..]
        );

        let apps = page(&db, "actor", "token", None, Mode::Apps).await.unwrap();
        let app_ids: Vec<_> = apps.iter().map(|r| r["messageId"].as_str()).collect();
        // Apps orders by message created_at DESC, id ASC, HTML-only, member-only.
        assert_eq!(app_ids, vec![Some("b2"), Some("b3"), Some("b1")]);
        assert_eq!(
            page(&db, "actor", "token", Some(&apps[0]), Mode::Apps)
                .await
                .unwrap(),
            apps[1..]
        );
    }
}
