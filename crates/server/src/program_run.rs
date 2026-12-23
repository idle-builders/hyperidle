pub async fn create(
    tx: &tokio_postgres::Transaction<'_>,
    actor: &str,
    team_id: Option<&str>,
    program: &str,
    discipline: Option<&str>,
    source_document_id: Option<&str>,
    now: &str,
) -> Result<String, tokio_postgres::Error> {
    let team = tx
        .query_opt(
            "SELECT id, name FROM teams
             WHERE CASE WHEN $1::text IS NULL THEN is_global ELSE id = $1 END
             LIMIT 1",
            &[&team_id.filter(|id| !id.is_empty())],
        )
        .await?;
    let owner = tx
        .query_opt(
            "SELECT owner.id, owner.name FROM users AS actor
             JOIN users AS owner ON owner.id = CASE
                 WHEN actor.kind = 'human' THEN actor.id ELSE NULLIF(actor.owner_user_id, '') END
             WHERE actor.id = $1",
            &[&actor],
        )
        .await?;
    let (owner_id, owner_label, category) = match &owner {
        Some(owner) => (
            Some(owner.get::<_, &str>("id")),
            owner
                .get::<_, &str>("name")
                .split(js_whitespace)
                .find(|part| !part.is_empty()),
            "individual",
        ),
        None => (None, team.as_ref().map(|row| row.get("name")), "team"),
    };
    let owner_label = owner_label
        .filter(|label| !label.is_empty())
        .unwrap_or("Team");
    let mut characters = program.chars();
    let display = match characters.next() {
        Some(first) => format!(
            "{}{}",
            first.to_uppercase(),
            characters.as_str().to_lowercase()
        ),
        None => String::new(),
    };
    let name = format!("{display} for {owner_label}");
    let team_id = team.as_ref().map(|row| row.get::<_, &str>("id"));
    let row = tx
        .query_one(
            "WITH created AS (
                 INSERT INTO users (
                     id, kind, name, role, status, created_at, run, program, discipline,
                     owner_user_id, agent_category
                 ) VALUES (
                     gen_random_uuid()::text, 'ai', $1, 'agent', 'active', $2, true, $3,
                     COALESCE($4, (SELECT discipline FROM documents WHERE id = NULLIF($5, ''))),
                     $6, $7
                 ) RETURNING id
             ), membership AS (
                 INSERT INTO user_teams (user_id, team_id)
                 SELECT id, $8::text FROM created WHERE $8 IS NOT NULL
             )
             SELECT id FROM created",
            &[
                &name,
                &now,
                &program,
                &discipline,
                &source_document_id,
                &owner_id,
                &category,
                &team_id,
            ],
        )
        .await?;
    row.try_get("id")
}

pub async fn retire(
    tx: &tokio_postgres::Transaction<'_>,
    actor: &str,
    existing_members: &[String],
    program: &str,
) -> Result<Vec<String>, tokio_postgres::Error> {
    if existing_members.is_empty() {
        return Ok(Vec::new());
    }
    let rows = tx
        .query(
            "WITH retired AS (
                 UPDATE users SET status = 'retired'
                 WHERE id = ANY($1) AND run AND status = 'active' AND program = $2
                   AND owner_user_id IS NOT DISTINCT FROM (
                       SELECT CASE WHEN kind = 'human' THEN id ELSE owner_user_id END
                       FROM users WHERE id = $3
                   )
                 RETURNING id
             )
             SELECT id FROM retired ORDER BY array_position($1, id)",
            &[&existing_members, &program, &actor],
        )
        .await?;
    rows.into_iter().map(|row| row.try_get("id")).collect()
}

fn js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn database() -> tokio_postgres::Client {
        let (client, connection) = tokio_postgres::connect(
            &std::env::var("HYPERIDLE_TEST_PG").unwrap(),
            tokio_postgres::NoTls,
        )
        .await
        .unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        client.batch_execute("
            SET search_path=pg_temp;
            CREATE TEMP TABLE users (
                id text PRIMARY KEY, kind text, name text, role text, status text,
                created_at text, run boolean DEFAULT false, program text, discipline text,
                owner_user_id text, agent_category text
            );
            CREATE TEMP TABLE teams (id text PRIMARY KEY, name text, is_global boolean);
            CREATE TEMP TABLE user_teams (user_id text, team_id text, is_default_runner boolean DEFAULT false);
            CREATE TEMP TABLE documents (id text PRIMARY KEY, discipline text);
            INSERT INTO teams VALUES ('global', 'Company', true), ('local', 'Studio', false);
            INSERT INTO documents VALUES ('doc', 'Design');
            INSERT INTO users (id, kind, name, owner_user_id) VALUES
                ('person', 'human', '  Ada Lovelace  ', NULL),
                ('agent', 'ai', 'Assistant', 'person'),
                ('unowned', 'ai', 'Assistant', NULL);
        ").await.unwrap();
        client
    }

    #[tokio::test]
    #[ignore]
    async fn creates_named_runs_with_owner_team_and_discipline() {
        let mut client = database().await;
        let tx = client.transaction().await.unwrap();
        for (actor, team, discipline, source, expected) in [
            (
                "agent",
                Some("local"),
                None,
                Some("doc"),
                (
                    "Codex for Ada",
                    Some("person"),
                    "individual",
                    Some("Design"),
                    Some("local"),
                ),
            ),
            (
                "unowned",
                None,
                Some("Writing"),
                Some("doc"),
                (
                    "Codex for Company",
                    None,
                    "team",
                    Some("Writing"),
                    Some("global"),
                ),
            ),
            (
                "person",
                Some("missing"),
                None,
                Some("missing"),
                ("Codex for Ada", Some("person"), "individual", None, None),
            ),
        ] {
            let id = create(&tx, actor, team, "cODEX", discipline, source, "now")
                .await
                .unwrap();
            let row = tx
                .query_one(
                    "SELECT name, owner_user_id, agent_category, discipline, team_id
                 FROM users LEFT JOIN user_teams ON user_id = id
                 WHERE id = $1 AND id::uuid IS NOT NULL AND kind = 'ai' AND role = 'agent'
                 AND status = 'active' AND run AND program = 'cODEX' AND created_at = 'now'",
                    &[&id],
                )
                .await
                .unwrap();
            assert_eq!(
                (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4)),
                expected
            );
        }
    }

    #[tokio::test]
    #[ignore]
    async fn retires_only_original_active_runs_for_the_same_owner_and_program() {
        let mut client = database().await;
        let tx = client.transaction().await.unwrap();
        tx.batch_execute(
            "
            INSERT INTO users (id, run, program, owner_user_id, status) VALUES
                ('match', true, 'codex', 'person', 'active'),
                ('outside', true, 'codex', 'person', 'active'),
                ('other-program', true, 'claude', 'person', 'active'),
                ('other-owner', true, 'codex', 'someone', 'active'),
                ('already-retired', true, 'codex', 'person', 'retired'),
                ('named-agent', false, 'codex', 'person', 'active'),
                ('team-run', true, 'codex', NULL, 'active');
        ",
        )
        .await
        .unwrap();
        let members = [
            "match",
            "match",
            "other-program",
            "other-owner",
            "already-retired",
            "named-agent",
            "team-run",
        ]
        .map(String::from);
        assert_eq!(
            retire(&tx, "agent", &members, "codex").await.unwrap(),
            ["match"]
        );
        assert!(
            retire(&tx, "person", &members, "codex")
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            retire(&tx, "unowned", &members, "codex").await.unwrap(),
            ["team-run"]
        );
        let rows = tx
            .query(
                "SELECT id FROM users WHERE status = 'retired' ORDER BY id",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| row.get::<_, &str>(0))
                .collect::<Vec<_>>(),
            ["already-retired", "match", "team-run"]
        );
    }

    #[tokio::test]
    #[ignore]
    async fn owner_label_uses_javascript_whitespace_and_ignores_empty_owner_ref() {
        let mut client = database().await;
        let tx = client.transaction().await.unwrap();
        tx.batch_execute(
            "INSERT INTO users (id, kind, name, owner_user_id) VALUES
                ('bom', 'human', '\u{feff}Ada Lovelace', NULL),
                ('nel', 'human', 'Ada\u{0085}Lovelace', NULL),
                ('only-bom', 'human', '\u{feff}', NULL),
                ('', 'human', 'Ghost', NULL),
                ('empty-owner', 'ai', 'Helper', '');",
        )
        .await
        .unwrap();
        for (actor, expected_name, expected_owner, expected_category) in [
            ("bom", "Codex for Ada", Some("bom"), "individual"),
            (
                "nel",
                "Codex for Ada\u{0085}Lovelace",
                Some("nel"),
                "individual",
            ),
            ("only-bom", "Codex for Team", Some("only-bom"), "individual"),
            ("empty-owner", "Codex for Company", None, "team"),
        ] {
            let id = create(&tx, actor, None, "codex", None, None, "now")
                .await
                .unwrap();
            let row = tx
                .query_one(
                    "SELECT name, owner_user_id, agent_category FROM users WHERE id = $1",
                    &[&id],
                )
                .await
                .unwrap();
            assert_eq!(
                (
                    row.get::<_, String>(0),
                    row.get::<_, Option<String>>(1),
                    row.get::<_, String>(2),
                ),
                (
                    expected_name.to_owned(),
                    expected_owner.map(str::to_owned),
                    expected_category.to_owned(),
                )
            );
        }
    }
}
