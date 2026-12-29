use serde_json::{Value, json};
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

/// Gives each thread its `computedTitle`. The caller has checked them in this snapshot.
pub async fn add(db: &impl GenericClient, actor: &str, threads: &mut [Value]) -> Result<(), Error> {
    let mut unresolved = Vec::new();
    let mut document_ids = Vec::new();
    let mut team_ids = Vec::new();
    let mut participant_ids = HashSet::new();
    for thread in threads {
        let text = |key: &str| thread[key].as_str().unwrap_or_default().to_owned();
        let (id, kind, host) = (text("id"), text("hostKind"), text("hostId"));
        // Every document's, titled or not: the limit below counts them all.
        if kind == "document" {
            document_ids.push(host.clone());
        }
        let participants: Vec<String> = thread["members"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|part| part.as_str().map(str::to_owned))
            .collect();
        participant_ids.extend(participants.iter().cloned());
        if let Some(title) = thread["title"].as_str().filter(|title| has_title(title)) {
            thread["computedTitle"] = json!(title);
            continue;
        }
        if kind == "team" {
            team_ids.push(id.clone());
        }
        unresolved.push((thread, id, kind, host, participants));
    }

    if unresolved.is_empty() {
        return Ok(());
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
    for (thread, id, kind, host, participants) in unresolved {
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
        thread["computedTitle"] = json!(title);
    }
    Ok(())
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
            CREATE TEMP TABLE users (id text, name text, owner_user_id text, run bool, status text);
            CREATE TEMP TABLE documents (id text, title text, parent_kind text, scope_kind text, scope_id text, slot text, updated_at text DEFAULT '1');
            CREATE TEMP TABLE tasks (id text, title text, thread_id text, parent_task_id text, position int, created_at text);
            INSERT INTO users VALUES
                ('me','Me',NULL,false,'active'), ('bot','Bot','me',false,'active'),
                ('old','A retired run',NULL,true,'retired'), ('z','Zed',NULL,false,'retired'),
                ('blank','','me',false,'active'), ('other','Other','me',false,'active');
            INSERT INTO documents VALUES
                ('private','Secret',NULL,'user','z','ordinary'),
                ('owned','Owned',NULL,'user','bot','ordinary'),
                ('artifact','', 'thread','user','z','ordinary');
            INSERT INTO tasks VALUES
                ('child','Child','task','root',0,'1'),
                ('root','Root','task',NULL,1,'1'),
                ('other','Other','task',NULL,1,'2'),
                ('cross','Cross-thread child','cross','root',0,'1');
            "#,
        )
        .await
        .unwrap();
        // id, stored title, host kind, host, members, and the title it gets.
        let rows: &[(&str, Option<&str>, &str, &str, &[&str], &str)] = &[
            (
                "stored",
                Some("  Saved  "),
                "agent",
                "bot",
                &["me", "other"],
                "  Saved  ",
            ),
            (
                "assistant",
                None,
                "agent",
                "bot",
                &["me", "bot"],
                "Assistant",
            ),
            ("left", None, "agent", "other", &["me", "z"], "Assistant"),
            ("dm", None, "user", "me", &["me", "old"], "A retired run"),
            ("blank", None, "user", "me", &["me", "blank"], "Assistant"),
            (
                "unknown",
                None,
                "user",
                "me",
                &["me", "absent"],
                "Unknown participant",
            ),
            (
                "private",
                None,
                "document",
                "private",
                &[],
                "Deleted document",
            ),
            ("owned", None, "document", "owned", &[], "Owned"),
            ("artifact", None, "document", "artifact", &[], ""),
            (
                "missing",
                None,
                "document",
                "missing",
                &[],
                "Deleted document",
            ),
            ("task", Some("   "), "team", "team", &["me", "z"], "Root"),
            ("cross", None, "team", "team", &[], "Cross-thread child"),
            (
                "group",
                None,
                "team",
                "team",
                &["z", "old", "me", "bot"],
                "Bot, Me +1",
            ),
            ("nobody", None, "team", "team", &[], "Untitled conversation"),
        ];
        let mut threads: Vec<Value> = rows
            .iter()
            .map(|(id, title, kind, host, members, _)| {
                json!({"id":id,"title":title,"hostKind":kind,"hostId":host,"members":members})
            })
            .collect();
        add(&tx, "me", &mut threads).await.unwrap();
        for (thread, row) in threads.iter().zip(rows) {
            assert_eq!(thread["computedTitle"], row.5, "{}", row.0);
        }
        tx.rollback().await.unwrap();
    }
}
