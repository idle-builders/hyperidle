use std::collections::{HashMap, HashSet};
use tokio_postgres::{Error, GenericClient};

struct Identity {
    name: String,
    owner: Option<String>,
    retired: bool,
}

fn has_title(title: &str) -> bool {
    // JavaScript's trim includes BOM and excludes NEXT LINE.
    title
        .chars()
        .any(|c| c != '\u{feff}' && (!c.is_whitespace() || c == '\u{85}'))
}

/// Resolve titles for threads the caller has already checked in this snapshot.
pub async fn titles(
    db: &impl GenericClient,
    actor: &str,
    ids: &[String],
) -> Result<HashMap<String, String>, Error> {
    let mut result = HashMap::new();
    if ids.is_empty() {
        return Ok(result);
    }

    let mut unresolved = Vec::new();
    let mut document_ids = Vec::new();
    let mut team_ids = Vec::new();
    let mut participant_ids = HashSet::new();
    for row in db
        .query(
            "SELECT id, title, host_kind, host_id, participants FROM threads WHERE id = ANY($1)",
            &[&ids],
        )
        .await?
    {
        let id: String = row.try_get("id")?;
        let kind: String = row.try_get("host_kind")?;
        let host: String = row.try_get("host_id")?;
        if kind == "document" {
            document_ids.push(host.clone());
        }
        let participants: Vec<String> = serde_json::from_str(row.try_get("participants")?)
            .ok()
            .filter(|parts: &Vec<String>| parts.iter().all(|part| !part.is_empty()))
            .unwrap_or_default();
        participant_ids.extend(participants.iter().cloned());
        let stored: Option<String> = row.try_get("title")?;
        if let Some(title) = stored.filter(|title| has_title(title)) {
            result.insert(id, title);
            continue;
        }
        if kind == "team" {
            team_ids.push(id.clone());
        }
        unresolved.push((id, kind, host, participants));
    }

    let mut identities = HashMap::new();
    if !participant_ids.is_empty() {
        let participant_ids: Vec<_> = participant_ids.into_iter().collect();
        for row in db
            .query(
                "SELECT id, name, owner_user_id, (run IS TRUE AND status = 'retired') AS retired
             FROM users WHERE id = ANY($1)",
                &[&participant_ids],
            )
            .await?
        {
            identities.insert(
                row.try_get::<_, String>("id")?,
                Identity {
                    name: row.try_get("name")?,
                    owner: row.try_get("owner_user_id")?,
                    retired: row.try_get("retired")?,
                },
            );
        }
    }

    let mut documents = HashMap::<String, String>::new();
    if !document_ids.is_empty() {
        for row in db
            .query(
                "SELECT d.id, d.title FROM documents d
             WHERE d.id = ANY($1) AND (
                 d.parent_kind IN ('task', 'thread') OR d.scope_kind <> 'user'
                 OR d.slot <> 'ordinary' OR d.scope_id = $2
                 OR EXISTS (SELECT 1 FROM users u WHERE u.id = d.scope_id AND u.owner_user_id = $2)
             )
             ORDER BY d.updated_at DESC, d.id LIMIT 200",
                &[&document_ids, &actor],
            )
            .await?
        {
            documents.insert(row.try_get("id")?, row.try_get("title")?);
        }
    }

    let mut tasks = HashMap::<String, String>::new();
    if !team_ids.is_empty() {
        for row in db
            .query(
                "SELECT DISTINCT ON (t.thread_id) t.thread_id, t.title
             FROM tasks t
             WHERE t.thread_id = ANY($1) AND NOT EXISTS (
                 SELECT 1 FROM tasks parent
                 WHERE parent.id = t.parent_task_id AND parent.thread_id = t.thread_id
             )
             ORDER BY t.thread_id, t.position, t.created_at, t.id",
                &[&team_ids],
            )
            .await?
        {
            tasks.insert(row.try_get("thread_id")?, row.try_get("title")?);
        }
    }

    let owned = |identity: Option<&Identity>| {
        identity.and_then(|entry| entry.owner.as_deref()) == Some(actor)
    };
    for (id, kind, host, participants) in unresolved {
        let title = if participants.len() == 2 && kind == "agent" && owned(identities.get(&host)) {
            "Assistant".into()
        } else if participants.len() == 2
            && matches!(kind.as_str(), "user" | "agent")
            && let Some(other) = participants.iter().find(|part| part.as_str() != actor)
        {
            match identities.get(other) {
                Some(entry) if !entry.name.is_empty() => entry.name.clone(),
                entry if owned(entry) => "Assistant".into(),
                _ => "Unknown participant".into(),
            }
        } else if kind == "document" {
            documents
                .get(&host)
                .cloned()
                .unwrap_or_else(|| "Deleted document".into())
        } else if let Some(title) = tasks.remove(&id).filter(|title| !title.is_empty()) {
            title
        } else {
            let mut names: Vec<_> = participants
                .iter()
                .filter_map(|part| identities.get(part))
                .filter(|entry| !entry.retired)
                .map(|entry| entry.name.as_str())
                .collect();
            // JavaScript sorts strings by UTF-16 code units.
            names.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
            match names.as_slice() {
                [] => "Untitled conversation".into(),
                [name] => (*name).into(),
                [first, second] => format!("{first}, {second}"),
                [first, second, rest @ ..] => format!("{first}, {second} +{}", rest.len()),
            }
        };
        result.insert(id, title);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn resolves_title_ladder() {
        let config = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (mut db, connection) = tokio_postgres::connect(&config, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(connection);
        let tx = db.transaction().await.unwrap();
        tx.batch_execute(
            r#"
            CREATE TEMP TABLE threads (id text, title text, host_kind text, host_id text, participants text);
            CREATE TEMP TABLE users (id text, name text, owner_user_id text, run bool, status text);
            CREATE TEMP TABLE documents (id text, title text, parent_kind text, scope_kind text, scope_id text, slot text, updated_at text DEFAULT '1');
            CREATE TEMP TABLE tasks (id text, title text, thread_id text, parent_task_id text, position int, created_at text);
            INSERT INTO users VALUES
                ('me','Me',NULL,false,'active'), ('bot','Bot','me',false,'active'),
                ('old','A retired run',NULL,true,'retired'), ('z','Zed',NULL,false,'retired'),
                ('blank','','me',false,'active');
            INSERT INTO documents VALUES
                ('private','Secret',NULL,'user','z','ordinary'),
                ('owned','Owned',NULL,'user','bot','ordinary'),
                ('artifact','', 'thread','user','z','ordinary');
            INSERT INTO tasks VALUES
                ('child','Child','task','root',0,'1'),
                ('root','Root','task',NULL,1,'1'),
                ('other','Other','task',NULL,1,'2'),
                ('cross','Cross-thread child','cross','root',0,'1');
            INSERT INTO threads VALUES
                ('stored','  Saved  ','agent','bot','["me","bot"]'),
                ('assistant',NULL,'agent','bot','["me","bot"]'),
                ('dm',NULL,'user','me','["me","old"]'),
                ('blank',NULL,'user','me','["me","blank"]'),
                ('unknown',NULL,'user','me','["me","absent"]'),
                ('private',NULL,'document','private','[]'),
                ('owned',NULL,'document','owned','[]'),
                ('artifact',NULL,'document','artifact','[]'),
                ('missing',NULL,'document','missing','[]'),
                ('task','   ','team','team','["me","z"]'),
                ('cross',NULL,'team','team','[]'),
                ('group',NULL,'team','team','["z","old","me","bot"]'),
                ('malformed',NULL,'team','team','["me",""]');
            "#,
        )
        .await
        .unwrap();
        let expected = [
            ("stored", "  Saved  "),
            ("assistant", "Assistant"),
            ("dm", "A retired run"),
            ("blank", "Assistant"),
            ("unknown", "Unknown participant"),
            ("private", "Deleted document"),
            ("owned", "Owned"),
            ("artifact", ""),
            ("missing", "Deleted document"),
            ("task", "Root"),
            ("cross", "Cross-thread child"),
            ("group", "Bot, Me +1"),
            ("malformed", "Untitled conversation"),
        ];
        let mut ids: Vec<_> = expected.iter().map(|(id, _)| id.to_string()).collect();
        ids.push("absent".into());
        assert_eq!(
            titles(&tx, "me", &ids).await.unwrap(),
            expected
                .into_iter()
                .map(|(id, title)| (id.into(), title.into()))
                .collect()
        );
        assert!(titles(&tx, "me", &[]).await.unwrap().is_empty());
        tx.rollback().await.unwrap();
    }
}
