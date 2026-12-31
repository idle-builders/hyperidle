pub const VISIBLE: &str = "(d.parent_kind IN ('task', 'thread') OR d.scope_kind <> 'user'
                OR d.slot <> 'ordinary' OR d.scope_id = $1
                OR EXISTS (SELECT FROM users u WHERE u.id = d.scope_id AND u.owner_user_id = $1))";
use hyperidle_pg::{Error, GenericClient};
use serde_json::Value;

macro_rules! document_as {
    () => {
        "CASE
            WHEN d.parent_kind IN ('task', 'thread') THEN 'artifact'
            WHEN d.scope_kind = 'user' AND d.parent_kind IS NULL
                AND d.slot = 'ordinary' THEN 'memory'
            ELSE 'document'
        END"
    };
}

macro_rules! public_row {
    ($body:literal) => {
        concat!(
            "json_build_object(
        'id', d.id, 'scopeKind', d.scope_kind, 'scopeId', d.scope_id,
        'title', d.title, ",
            $body,
            "'format', d.format,
        'status', d.status, 'version', d.version, 'slot', d.slot,
        'parentKind', d.parent_kind, 'parentId', d.parent_id, 'position', d.position,
        'confidence', d.confidence, 'meta', d.meta, 'readCount', d.read_count,
        'lastReadAt', d.last_read_at, 'sessionUseCount', d.session_use_count,
        'lastUsedAt', d.last_used_at, 'updatedBy', d.updated_by, 'createdAt', d.created_at,
        'updatedAt', d.updated_at, 'discipline', d.discipline, 'icon', d.icon,
        'as', ",
            document_as!(),
            ")::text"
        )
    };
}

/// SQL expression returning the public row as JSON text for a documents alias of d.
pub const PROJECTION: &str = public_row!("'body', d.body, ");
/// The public row without its body, for lists.
pub const LIST: &str = public_row!("");
pub const TITLES: &str = "json_build_object('id',d.id,'title',d.title)::text";

fn ids(value: &Value) -> Option<Vec<&str>> {
    value.as_array()?.iter().map(Value::as_str).collect()
}

fn integer(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| value.as_f64().map(|n| n as i64))
}

/// Search documents for an authenticated actor using validated search filters.
pub async fn rows(
    db: &impl GenericClient,
    actor: &str,
    input: &Value,
) -> Result<Vec<Value>, Error> {
    search(db, actor, input, PROJECTION).await
}

pub async fn search(
    db: &impl GenericClient,
    actor: &str,
    input: &Value,
    projection: &str,
) -> Result<Vec<Value>, Error> {
    let in_tree = input["inTree"].as_bool().unwrap_or(false);
    let parent = &input["parent"];
    let parent_kind = parent["kind"].as_str();
    let parent_id = parent["id"].as_str();
    let parent_ids = ids(&parent["ids"]);
    let document_ids = ids(&input["ids"]);
    let pattern = input["text"].as_str().map(|text| {
        let mut pattern = String::from("%");
        for ch in text.chars() {
            if matches!(ch, '\\' | '%' | '_') {
                pattern.push('\\');
            }
            pattern.push(ch);
        }
        pattern.push('%');
        pattern
    });
    let limit = integer(&input["limit"]).unwrap_or(200);
    let offset = integer(&input["offset"]).unwrap_or(0);
    let order = match input["sort"].as_str() {
        Some("least_used") => "COALESCE(d.last_used_at, d.created_at), d.id",
        Some("most_read") => "d.read_count DESC, d.id",
        _ if in_tree || parent_kind.is_some() => "d.position, d.title",
        _ => "d.updated_at DESC, d.id",
    };

    // The actor (including system actors) and their directly owned users are
    // the only subjects allowed to see ordinary private documents.
    let sql = format!(
        r"SELECT {projection} FROM documents d
         WHERE {VISIBLE}
           AND CASE WHEN $2::boolean THEN d.parent_kind IS NULL OR d.parent_kind = 'document'
                    WHEN $3::text IS NOT NULL THEN d.parent_kind = $3
                        AND CASE WHEN $4::text IS NOT NULL THEN d.parent_id = $4
                                 ELSE d.parent_id = ANY($5::text[]) END
                    ELSE true END
           AND ($6::text IS NULL OR {} = $6)
           AND ($7::text[] IS NULL OR d.id = ANY($7))
           AND ($8::text IS NULL OR d.title ILIKE $8 ESCAPE chr(92) OR d.body ILIKE $8 ESCAPE chr(92))
           AND ($9::text IS NULL OR d.slot = $9)
           AND ($10::text IS NULL OR d.status = $10)
           AND ($11::text IS NULL OR d.scope_kind = $11)
           AND ($12::text IS NULL OR lower(d.discipline) = lower($12))
           AND ($13::text IS NULL OR (COALESCE(d.last_used_at, d.created_at) < $13
                                   AND COALESCE(d.last_read_at, d.created_at) < $13))
         ORDER BY {order} LIMIT $14 OFFSET $15",
        document_as!()
    );
    db.query(
        &sql,
        &[
            &actor,
            &in_tree,
            &parent_kind,
            &parent_id,
            &parent_ids,
            &input["as"].as_str(),
            &document_ids,
            &pattern,
            &input["slot"].as_str(),
            &input["status"].as_str(),
            &input["scopeKind"].as_str(),
            &input["discipline"].as_str(),
            &input["unusedSince"].as_str(),
            &limit,
            &offset,
        ],
    )
    .await?
    .into_iter()
    .map(|row| {
        let json: &str = row.try_get(0)?;
        Ok(serde_json::from_str(json).expect("json_build_object returns valid JSON"))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn document_search_in_postgres() {
        let connection_string = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (db, connection) = hyperidle_pg::connect(&connection_string).await.unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        db.batch_execute(
            "CREATE TEMP TABLE users (id text PRIMARY KEY, owner_user_id text);
             CREATE TEMP TABLE documents (
                id text PRIMARY KEY, scope_kind text NOT NULL, scope_id text,
                title text NOT NULL, body text NOT NULL DEFAULT '', format text DEFAULT 'markdown',
                status text DEFAULT 'active', version integer DEFAULT 1, slot text NOT NULL,
                parent_kind text, parent_id text, position integer DEFAULT 0, confidence text,
                meta text, read_count integer DEFAULT 0, last_read_at text,
                session_use_count integer DEFAULT 0, last_used_at text, updated_by text DEFAULT 'me',
                created_at text DEFAULT '2025-01-01', updated_at text DEFAULT '2025-01-01',
                discipline text, icon text
             );
             INSERT INTO users VALUES ('agent', 'me'), ('other', 'someone'), ('system:propagation', NULL);
             INSERT INTO documents
                (id, scope_kind, scope_id, title, slot, parent_kind, parent_id, position, read_count,
                 last_used_at, last_read_at, discipline, body, updated_at)
             VALUES
                ('self', 'user', 'me', 'Mine', 'ordinary', NULL, NULL, 0, 0, NULL, NULL, NULL, '', '2025-04-01'),
                ('owned', 'user', 'agent', 'Owned', 'ordinary', NULL, NULL, 0, 2, NULL, NULL, NULL, '', '2025-04-01'),
                ('private', 'user', 'other', 'Hidden', 'ordinary', NULL, NULL, 0, 99, NULL, NULL, NULL, '', '2025-05-01'),
                ('artifact', 'user', 'other', 'Artifact', 'ordinary', 'task', 'T1', 0, 3, '2025-03-01', NULL, NULL, '', '2025-04-01'),
                ('rule', 'user', 'other', 'Rule', 'rule', 'agent', 'other', 0, 1, NULL, NULL, NULL, '', '2025-04-01'),
                ('team', 'team', 'any', 'Zoo', 'ordinary', NULL, NULL, 2, 2, NULL, '2025-04-01', 'ENG', 'Literal %_', '2025-04-02'),
                ('child', 'user', 'agent', 'Child', 'ordinary', 'document', 'team', 1, 0, NULL, NULL, NULL, 'Literal xy', '2025-04-01');",
        )
        .await
        .unwrap();

        let cases = [
            (
                "me",
                json!({}),
                vec!["team", "artifact", "child", "owned", "rule", "self"],
            ),
            (
                "system:propagation",
                json!({}),
                vec!["team", "artifact", "rule"],
            ),
            ("me", json!({"as":"memory"}), vec!["owned", "self"]),
            ("me", json!({"as":"artifact"}), vec!["artifact"]),
            (
                "me",
                json!({"as":"document"}),
                vec!["team", "child", "rule"],
            ),
            (
                "me",
                json!({"inTree":true}),
                vec!["self", "owned", "child", "team"],
            ),
            (
                "me",
                json!({"parent":{"kind":"task","id":"T1"}}),
                vec!["artifact"],
            ),
            (
                "me",
                json!({"parent":{"kind":"document","ids":["team","other"]}}),
                vec!["child"],
            ),
            ("me", json!({"ids":["private","team"]}), vec!["team"]),
            (
                "me",
                json!({"text":"literal %_", "slot":"ordinary","scopeKind":"team","status":"active","discipline":"Eng"}),
                vec!["team"],
            ),
            ("me", json!({"status":"archived"}), vec![]),
            (
                "me",
                json!({"sort":"most_read","limit":2,"offset":1}),
                vec!["owned", "team"],
            ),
            (
                "me",
                json!({"sort":"most_read","limit":2.0,"offset":1.0}),
                vec!["owned", "team"],
            ),
            (
                "me",
                json!({"sort":"least_used","unusedSince":"2025-03-01"}),
                vec!["child", "owned", "rule", "self"],
            ),
        ];
        for (actor, input, expected) in cases {
            let result = rows(&db, actor, &input).await.unwrap();
            let ids: Vec<_> = result
                .iter()
                .map(|row| row["id"].as_str().unwrap())
                .collect();
            assert_eq!(ids, expected, "{actor} {input}");
        }

        let result = rows(&db, "me", &json!({"ids":["owned"]})).await.unwrap();
        assert_eq!(
            result,
            vec![json!({
                "id":"owned","scopeKind":"user","scopeId":"agent","title":"Owned","body":"",
                "format":"markdown","status":"active","version":1,"slot":"ordinary",
                "parentKind":null,"parentId":null,"position":0,"confidence":null,"meta":null,
                "readCount":2,"lastReadAt":null,"sessionUseCount":0,"lastUsedAt":null,
                "updatedBy":"me","createdAt":"2025-01-01","updatedAt":"2025-04-01",
                "discipline":null,"icon":null,"as":"memory"
            })]
        );

        let mut listed = result[0].clone();
        listed.as_object_mut().unwrap().remove("body");
        let input = json!({"ids":["owned"]});
        assert_eq!(search(&db, "me", &input, LIST).await.unwrap(), vec![listed]);
    }
}
