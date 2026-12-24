// Each projection accepts malformed JSON and JSONB-incompatible escapes.
macro_rules! project {
    ($expression:expr, $alias:literal) => {
        concat!(
            "(select ",
            $expression,
            " from (select case when pg_input_is_valid(m.payload, 'jsonb')
                then m.payload::jsonb end as p) as parsed) as ",
            $alias
        )
    };
}

macro_rules! payload_string {
    ($field:literal) => {
        concat!(
            "case when jsonb_typeof(p->'",
            $field,
            "') = 'string' then p->>'",
            $field,
            "' end"
        )
    };
}

macro_rules! bounded_string {
    ($field:literal, $bytes:literal) => {
        concat!(
            "case when jsonb_typeof(p->'",
            $field,
            "') = 'string'
                and btrim(p->>'",
            $field,
            "') <> ''
                and octet_length(p->>'",
            $field,
            "') <= ",
            $bytes,
            " then p->>'",
            $field,
            "' end"
        )
    };
}

macro_rules! visible {
    () => {
        "m.redacted_at is null and p->'redacted' is distinct from 'true'::jsonb"
    };
}

/// Bounded message window projections for `messages AS m`.
pub const COLUMNS: &str = concat!(
    project!(
        concat!(
            "case when ",
            visible!(),
            " and m.type='plain' and coalesce(p->>'format','markdown')='markdown'
    and jsonb_typeof(p->'refs')='array' then array(select distinct ref->>'sourceText'
    from jsonb_array_elements(p->'refs') ref where ref->>'kind'='mention'
    and jsonb_typeof(ref->'sourceText')='string' and left(ref->>'sourceText',1)='@'
    and octet_length(ref->>'sourceText')<=512 limit 64) end"
        ),
        "mention_names"
    ),
    ", ",
    project!(
        concat!(
            "case when ",
            visible!(),
            " and m.type='verdict' and p->>'decision' in ('approve','reject') then p->>'decision' end"
        ),
        "decision"
    ),
    ", ",
    project!(
        concat!(
            "case when ",
            visible!(),
            " and m.type='verdict' then ",
            bounded_string!("resolvesMessageId", 2048),
            " end"
        ),
        "review_target"
    ),
    ", ",
    project!(
        concat!(
            "coalesce(",
            visible!(),
            " and m.type='plain' and coalesce(p->>'format','markdown')='markdown'
            and jsonb_typeof(p->'change'->'from')='string'
            and jsonb_typeof(p->'change'->'to')='string', false)"
        ),
        "has_change"
    ),
    ", ",
    project!(
        concat!(
            "coalesce(",
            visible!(),
            " and m.type='plain' and p->>'format'='html',false)"
        ),
        "is_app"
    ),
    ", ",
    project!(
        concat!(
            "case when not (",
            visible!(),
            ") then null
                when m.type = 'questionnaire' then left(concat_ws(' — ', ",
            payload_string!("title"),
            ", ",
            payload_string!("question"),
            "), 2049)
                when m.type <> 'plain' then coalesce(left(case m.type
                    when 'answer' then coalesce(nullif(",
            payload_string!("option"),
            ", ''), ",
            payload_string!("text"),
            ")
                    when 'review' then ",
            payload_string!("title"),
            "
                    when 'verdict' then ",
            payload_string!("note"),
            "
                    end, 2049), 'Structured message')
                when p->>'format' = 'html' then 'HTML message'
                when p->>'format' <> 'markdown' then 'Structured message'
                else coalesce(left(",
            payload_string!("text"),
            ", 2049), 'Message')
            end"
        ),
        "payload"
    ),
    ", ",
    project!(
        concat!(
            "case when ",
            visible!(),
            " and m.type = 'plain'
            and coalesce(p->>'format', 'markdown') = 'markdown'
            then ",
            bounded_string!("huddle", 128),
            " end"
        ),
        "huddle"
    ),
    ", ",
    project!(
        concat!(
            "case when ",
            visible!(),
            " and m.type = 'huddle' then ",
            bounded_string!("startedAt", 64),
            " end"
        ),
        "started_at"
    ),
    ", ",
    project!(
        concat!(
            "case when ",
            visible!(),
            " and m.type = 'huddle' then ",
            bounded_string!("endedAt", 64),
            " end"
        ),
        "ended_at"
    ),
    ", ",
    project!(
        concat!(
            "coalesce(",
            visible!(),
            " and m.type = 'huddle'
            and jsonb_typeof(p->'endedAt') = 'null', false)"
        ),
        "ended_at_null"
    ),
    ", ",
    project!(
        concat!(
            "case when ",
            visible!(),
            " and m.type='plain'
            and coalesce(p->>'format', 'markdown') = 'markdown'
            and p#>>'{anchor,spot,kind}'='element'
            and octet_length((p->'anchor')::text)<=8192 then (p->'anchor')::text end"
        ),
        "element_anchor"
    )
);

#[cfg(test)]
mod tests {
    use super::COLUMNS;
    use tokio_postgres::NoTls;

    #[tokio::test]
    #[ignore = "requires PostgreSQL via HYPERIDLE_TEST_PG"]
    async fn projects_message_previews() {
        let config = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (client, connection) = tokio_postgres::connect(&config, NoTls).await.unwrap();
        let connection = tokio::spawn(connection);
        client.batch_execute("create temporary table messages (type text, payload text, redacted_at timestamptz)").await.unwrap();

        let long_text = "😀".repeat(2050);
        let long_payload = format!(r#"{{"text":"{long_text}"}}"#);
        let huddle_limit = format!(r#"{{"huddle":"{}"}}"#, "é".repeat(64));
        let huddle_over = format!(r#"{{"huddle":"{}"}}"#, "é".repeat(65));
        let date_over = format!(r#"{{"startedAt":"{}","endedAt":"   "}}"#, "é".repeat(33));
        for (kind, raw, redacted, expected) in [
            (
                "plain",
                "{",
                false,
                (Some("Message"), None, None, None, false),
            ),
            (
                "plain",
                r#"{"text":"\u0000"}"#,
                false,
                (Some("Message"), None, None, None, false),
            ),
            (
                "plain",
                &long_payload,
                false,
                (Some(&long_text[..2049 * 4]), None, None, None, false),
            ),
            (
                "plain",
                r#"{"format":"html","text":"hidden","huddle":"call"}"#,
                false,
                (Some("HTML message"), None, None, None, false),
            ),
            (
                "plain",
                r#"{"format":42,"text":"hidden","huddle":"call"}"#,
                false,
                (Some("Structured message"), None, None, None, false),
            ),
            (
                "plain",
                &huddle_limit,
                false,
                (
                    Some("Message"),
                    Some("é".repeat(64).as_str()),
                    None,
                    None,
                    false,
                ),
            ),
            (
                "plain",
                &huddle_over,
                false,
                (Some("Message"), None, None, None, false),
            ),
            (
                "plain",
                r#"{"format":"markdown","text":"","huddle":"call"}"#,
                false,
                (Some(""), Some("call"), None, None, false),
            ),
            (
                "plain",
                r#"{"text":"secret","huddle":"call","redacted":true}"#,
                false,
                (None, None, None, None, false),
            ),
            (
                "huddle",
                r#"{"startedAt":"start","endedAt":null}"#,
                true,
                (None, None, None, None, false),
            ),
            (
                "huddle",
                r#"{"startedAt":"start","endedAt":null}"#,
                false,
                (Some("Structured message"), None, Some("start"), None, true),
            ),
            (
                "huddle",
                r#"{"startedAt":42,"endedAt":"end"}"#,
                false,
                (Some("Structured message"), None, None, Some("end"), false),
            ),
            (
                "huddle",
                &date_over,
                false,
                (Some("Structured message"), None, None, None, false),
            ),
            (
                "huddle",
                "{}",
                false,
                (Some("Structured message"), None, None, None, false),
            ),
            (
                "questionnaire",
                r#"{"title":"T","question":"Q"}"#,
                false,
                (Some("T — Q"), None, None, None, false),
            ),
            (
                "questionnaire",
                r#"{"title":42,"question":false}"#,
                false,
                (Some(""), None, None, None, false),
            ),
            (
                "answer",
                r#"{"option":"","text":"fallback"}"#,
                false,
                (Some("fallback"), None, None, None, false),
            ),
            (
                "answer",
                r#"{"option":"selected","text":"fallback"}"#,
                false,
                (Some("selected"), None, None, None, false),
            ),
            (
                "review",
                r#"{"title":"Review"}"#,
                false,
                (Some("Review"), None, None, None, false),
            ),
            (
                "verdict",
                r#"{"note":"Verdict"}"#,
                false,
                (Some("Verdict"), None, None, None, false),
            ),
        ] {
            client
                .execute(
                    "insert into messages values ($1, $2, case when $3 then now() end)",
                    &[&kind, &raw, &redacted],
                )
                .await
                .unwrap();
            let row = client
                .query_one(&format!("select {COLUMNS} from messages as m"), &[])
                .await
                .unwrap();
            assert_eq!(
                (
                    row.get("payload"),
                    row.get("huddle"),
                    row.get("started_at"),
                    row.get("ended_at"),
                    row.get("ended_at_null")
                ),
                expected,
                "{kind} preview"
            );
            client.execute("delete from messages", &[]).await.unwrap();
        }
        drop(client);
        connection.await.unwrap().unwrap();
    }
}
