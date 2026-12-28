use crate::document_rows::{PROJECTION, VISIBLE, rows};
use serde_json::{Value, json};
use std::collections::HashMap;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use tokio_postgres::{Error, GenericClient};

// A single walk for the batch. A hidden parent cuts the path in both views.
async fn paths(
    db: &impl GenericClient,
    actor: &str,
    ids: &[&str],
    compact: bool,
) -> Result<HashMap<String, Vec<Value>>, Error> {
    let mut paths = HashMap::<String, Vec<Value>>::new();
    if ids.is_empty() {
        return Ok(paths);
    }
    let fields = if compact {
        "json_build_object('id',d.id,'title',d.title,'scopeKind',d.scope_kind,'version',d.version)::text"
    } else {
        PROJECTION
    };
    let sql = format!(
        "WITH RECURSIVE chain(start_id,parent_id,visited) AS (
 SELECT id,parent_id,ARRAY[id] FROM documents WHERE id=ANY($2) AND parent_kind='document'
 UNION ALL
 SELECT c.start_id,CASE WHEN d.parent_kind='document' THEN d.parent_id END,c.visited||d.id
 FROM chain c JOIN documents d ON d.id=c.parent_id
 WHERE cardinality(c.visited)<=32 AND NOT d.id=ANY(c.visited) AND {VISIBLE})
 SELECT c.start_id,{fields} FROM chain c JOIN documents d ON d.id=c.visited[cardinality(c.visited)]
 WHERE cardinality(c.visited)>1 ORDER BY cardinality(c.visited) DESC"
    );
    for row in db.query(&sql, &[&actor, &ids]).await? {
        paths
            .entry(row.try_get(0)?)
            .or_default()
            .push(serde_json::from_str(row.try_get(1)?).expect("SQL JSON"));
    }
    Ok(paths)
}

pub async fn open(db: &impl GenericClient, actor: &str, id: &str) -> Result<Option<Value>, Error> {
    let sql = format!(
        "UPDATE documents d SET read_count=read_count+1,last_read_at=$3 WHERE d.id=$2 AND {VISIBLE} RETURNING {PROJECTION}"
    );
    let doc = match db.query_opt(&sql, &[&actor, &id, &crate::now()]).await {
        Ok(None) => return Ok(None),
        Ok(Some(row)) => serde_json::from_str(row.try_get(0)?).expect("SQL JSON"),
        Err(_) => {
            hyperidle_domain::log::error(
                "document.document-actions",
                "document read bump failed",
                Value::Null,
            );
            let Some(doc) = rows(db, actor, &json!({"ids":[id]})).await?.pop() else {
                return Ok(None);
            };
            doc
        }
    };
    Ok(Some(view(db, actor, doc).await?))
}

pub async fn view(db: &impl GenericClient, actor: &str, doc: Value) -> Result<Value, Error> {
    let id = doc["id"].as_str().unwrap();
    let ancestors = paths(db, actor, &[id], false)
        .await?
        .remove(id)
        .unwrap_or_default();
    let children = rows(db, actor, &json!({"parent":{"kind":"document","id":id}})).await?;
    let parent = doc["parentKind"].as_str().zip(doc["parentId"].as_str());
    let filter = match parent {
        Some((kind, p)) => json!({"parent":{"kind":kind,"id":p}}),
        None => json!({"inTree":true}),
    };
    let mut siblings = rows(db, actor, &filter).await?;
    siblings.retain(|r| r["id"] != id && (parent.is_some() || r["parentKind"].is_null()));
    let meta=db.query_one("SELECT CASE $1::text WHEN 'factory' THEN 'Factory'
 WHEN 'team' THEN coalesce((SELECT name FROM teams WHERE id=nullif($2,'')),'Team')
 WHEN 'user' THEN coalesce((SELECT name FROM users WHERE id=nullif($2,'')),'Private') ELSE 'Shared' END,
 (SELECT count(DISTINCT user_id) FROM follows WHERE object_id=$3 AND user_id<>$4)",
 &[&doc["scopeKind"].as_str(),&doc["scopeId"].as_str(),&id,&actor]).await?;
    Ok(
        json!({"document":doc,"ancestors":ancestors,"children":children,"siblings":siblings,
 "scopeName":meta.try_get::<_,&str>(0)?,"followers":meta.try_get::<_,i64>(1)?}),
    )
}

fn score(doc: &Value, tokens: &[&str], now: i128) -> i32 {
    let mut tags = vec![doc["title"].as_str().unwrap_or_default().to_lowercase()];
    if let Some(meta) = doc["meta"]
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
    {
        tags.extend(
            meta["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_lowercase),
        );
    }
    let hits = tokens
        .iter()
        .filter(|&&t| tags.iter().any(|tag| tag.contains(t) || t.contains(tag)))
        .count();
    let relevance = hits as f64 / tokens.len().max(1) as f64;
    let recency = doc["updatedAt"]
        .as_str()
        .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        .map_or(0., |t| {
            (1. - (now - t.unix_timestamp_nanos() / 1_000_000) as f64 / 2_592_000_000.)
                .clamp(0., 1.)
        });
    let confidence = doc["confidence"]
        .as_str()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .unwrap_or(0.5)
        .clamp(0., 1.);
    ((0.55 * relevance + 0.2 * recency + 0.15 * confidence) / (0.55 + 0.2 + 0.15) * 100.).round()
        as i32
}

pub async fn session(
    db: &impl GenericClient,
    actor: &str,
    input: &Value,
) -> Result<Vec<Value>, Error> {
    let people: Vec<_> = input["people"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let sql=format!("WITH me AS (SELECT (SELECT discipline FROM users WHERE id=$1) discipline,coalesce($2::text,(SELECT min(team_id) FROM user_teams WHERE user_id=$1)) team),
 selected AS (SELECT d.id, CASE
 WHEN (d.scope_kind='factory' OR (d.scope_kind='team' AND d.scope_id=me.team) OR (d.scope_kind='user' AND d.scope_id=$1))
 AND (coalesce(d.discipline,'')='' OR lower(d.discipline)=lower(me.discipline) OR d.slot='agent_file')
 THEN CASE WHEN d.slot='ordinary' AND (d.scope_kind<>'factory' OR d.scope_id IS NULL)
 THEN CASE d.scope_kind WHEN 'factory' THEN 0 WHEN 'team' THEN 1 ELSE 2 END
 WHEN d.status='active' AND (d.slot IN ('skill','rule') OR (d.slot='agent_file' AND d.parent_id=$1)) THEN 3 END END bucket,
 d.slot='agent_file' AND d.parent_kind='agent' AND d.parent_id IN (SELECT id FROM users WHERE kind='human' AND id=ANY($3)) about
 FROM documents d CROSS JOIN me WHERE d.status<>'archived')
 SELECT {PROJECTION} FROM selected s JOIN documents d USING(id) WHERE s.bucket IS NOT NULL OR s.about ORDER BY s.bucket NULLS LAST,d.id");
    let mut result = Vec::<Value>::new();
    for r in db
        .query(&sql, &[&actor, &input["teamId"].as_str(), &people])
        .await?
    {
        result.push(serde_json::from_str(r.try_get(0)?).expect("SQL JSON"));
    }
    let about = input["about"].as_str().unwrap_or_default().to_lowercase();
    let tokens: Vec<_> = about
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| t.len() >= 3)
        .collect();
    let now = OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
    let n = result.partition_point(|v| v["slot"] == "ordinary");
    result[..n].sort_by_cached_key(|v| -score(v, &tokens, now));
    let ids: Vec<_> = result.iter().map(|v| v["id"].as_str().unwrap()).collect();
    let mut chain = paths(db, actor, &ids[..n], true).await?;
    if !ids.is_empty() {
        db.execute("UPDATE documents SET session_use_count=session_use_count+1,last_used_at=$2 WHERE id=ANY($1)",&[&ids,&crate::now()]).await?;
    }
    for doc in &mut result {
        doc["parentChain"] = json!(
            chain
                .remove(doc["id"].as_str().unwrap())
                .unwrap_or_default()
        );
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn session_returns_docs_when_actor_row_is_absent() {
        let connection_string = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (db, connection) = tokio_postgres::connect(&connection_string, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        db.batch_execute(
            "CREATE TEMP TABLE users (id text PRIMARY KEY, kind text NOT NULL, discipline text, owner_user_id text);
             CREATE TEMP TABLE user_teams (user_id text NOT NULL, team_id text NOT NULL);
             CREATE TEMP TABLE documents (
                id text PRIMARY KEY, scope_kind text NOT NULL, scope_id text,
                title text NOT NULL, body text NOT NULL DEFAULT '', format text DEFAULT 'markdown',
                status text DEFAULT 'active', version integer DEFAULT 1, slot text NOT NULL,
                parent_kind text, parent_id text, position integer DEFAULT 0, confidence text,
                meta text, read_count integer DEFAULT 0, last_read_at text,
                session_use_count integer DEFAULT 0, last_used_at text, updated_by text DEFAULT 'seed',
                created_at text DEFAULT '2025-01-01', updated_at text DEFAULT '2025-01-01T00:00:00.000Z',
                discipline text, icon text
             );
             INSERT INTO users VALUES ('pat', 'human', NULL, NULL);
             INSERT INTO documents (id, scope_kind, scope_id, title, slot, parent_kind, parent_id) VALUES
                ('fac', 'factory', NULL, 'Factory', 'ordinary', NULL, NULL),
                ('tm', 'team', 't1', 'Team', 'ordinary', NULL, NULL),
                ('about_pat', 'user', 'pat', 'About Pat', 'agent_file', 'agent', 'pat');",
        )
        .await
        .unwrap();

        let docs = session(
            &db,
            "missing-actor",
            &json!({"about": "", "teamId": "t1", "people": ["pat"]}),
        )
        .await
        .unwrap();
        let ids: Vec<_> = docs.iter().map(|d| d["id"].as_str().unwrap()).collect();
        assert_eq!(ids, vec!["fac", "tm", "about_pat"]);
    }

    #[tokio::test]
    #[ignore = "requires disposable PostgreSQL"]
    async fn a_session_gets_what_its_team_its_craft_and_itself_reach() {
        let connection_string = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (db, connection) = tokio_postgres::connect(&connection_string, tokio_postgres::NoTls)
            .await
            .unwrap();
        tokio::spawn(async move { connection.await.unwrap() });
        db.batch_execute(
            "CREATE TEMP TABLE users (id text PRIMARY KEY, kind text NOT NULL, discipline text, owner_user_id text);
             CREATE TEMP TABLE user_teams (user_id text NOT NULL, team_id text NOT NULL);
             CREATE TEMP TABLE documents (
                id text PRIMARY KEY, scope_kind text NOT NULL, scope_id text,
                title text NOT NULL, body text NOT NULL DEFAULT '', format text DEFAULT 'markdown',
                status text DEFAULT 'active', version integer DEFAULT 1, slot text NOT NULL,
                parent_kind text, parent_id text, position integer DEFAULT 0, confidence text,
                meta text, read_count integer DEFAULT 0, last_read_at text,
                session_use_count integer DEFAULT 0, last_used_at text, updated_by text DEFAULT 'seed',
                created_at text DEFAULT '2025-01-01', updated_at text DEFAULT '2025-01-01T00:00:00.000Z',
                discipline text, icon text
             );
             INSERT INTO users VALUES ('designer','ai','design',NULL), ('loner','ai',NULL,NULL),
                ('pat','human',NULL,NULL), ('sam','human',NULL,NULL), ('bot','ai',NULL,NULL);
             INSERT INTO user_teams VALUES ('designer','t1');
             INSERT INTO documents (id, scope_kind, scope_id, title, slot, discipline, status, parent_kind, parent_id) VALUES
                ('untagged','team','t1','a','ordinary',NULL,'active',NULL,NULL),
                ('design','team','t1','b','ordinary','Design','active',NULL,NULL),
                ('eng','team','t1','needle','ordinary','Engineering','active',NULL,NULL),
                ('other_team','team','t2','c','ordinary',NULL,'active',NULL,NULL),
                ('skill_factory','factory',NULL,'d','skill',NULL,'active',NULL,NULL),
                ('skill_team','team','t1','e','skill',NULL,'active',NULL,NULL),
                ('skill_other_team','team','t2','f','skill',NULL,'active',NULL,NULL),
                ('skill_design','factory',NULL,'g','skill','design','active',NULL,NULL),
                ('skill_eng','factory',NULL,'h','skill','engineering','active',NULL,NULL),
                ('skill_designer','user','designer','i','skill',NULL,'active',NULL,NULL),
                ('skill_loner','user','loner','j','skill',NULL,'active',NULL,NULL),
                ('rule','team','t1','k','rule',NULL,'active',NULL,NULL),
                ('prompt_factory','factory',NULL,'l','prompt',NULL,'active',NULL,NULL),
                ('prompt_team','team','t1','m','prompt',NULL,'active',NULL,NULL),
                ('me','user','designer','n','agent_file','engineering','active','agent','designer'),
                ('about_pat','user','pat','o','agent_file',NULL,'active','agent','pat'),
                ('about_sam','user','sam','p','agent_file',NULL,'archived','agent','sam'),
                ('about_bot','user','bot','q','agent_file',NULL,'active','agent','bot');",
        )
        .await
        .unwrap();
        let reach = async |actor: &str, input: Value| {
            let mut ids: Vec<String> = session(&db, actor, &input)
                .await
                .unwrap()
                .iter()
                .map(|d| d["id"].as_str().unwrap().to_owned())
                .collect();
            ids.sort();
            ids
        };

        assert_eq!(
            reach("designer", json!({"about": "needle"})).await,
            [
                "design",
                "me",
                "rule",
                "skill_design",
                "skill_designer",
                "skill_factory",
                "skill_team",
                "untagged"
            ]
        );
        assert_eq!(
            reach("loner", json!({"about": ""})).await,
            ["skill_factory", "skill_loner"]
        );
        assert_eq!(
            reach(
                "loner",
                json!({"about": "", "people": ["pat", "sam", "bot"]})
            )
            .await,
            ["about_pat", "skill_factory", "skill_loner"]
        );
    }
}
