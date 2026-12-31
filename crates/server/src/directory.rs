use std::collections::HashMap;

use hyperidle_domain::sort;
use hyperidle_pg::{Error, GenericClient};
use serde_json::{Value, json};

/// The public directory rows, in the order of their names, at most `limit` of them: 500 unless
/// asked for runs, which are all given. `online` says of each whether
/// they are connected, or an agent its owner's runner runs.
pub async fn rows(
    db: &impl GenericClient,
    input: &Value,
    online: bool,
) -> Result<Vec<Value>, Error> {
    let ids = input["ids"].as_array().map(|ids| {
        ids.iter()
            .map(|id| id.as_str().expect("validated user ID"))
            .collect::<Vec<_>>()
    });
    if ids.as_ref().is_some_and(Vec::is_empty) {
        return Ok(Vec::new());
    }

    let kind = input["kind"].as_str();
    let owner_id = input["ownerUserId"].as_str();
    let status = input["status"].as_str();
    let name = input["name"].as_str().map(str::to_lowercase);
    let discipline = input["discipline"].as_str();
    let team_id = input["teamId"].as_str();
    let runs = input["runs"].as_bool() == Some(true);

    let mut users = db
        .query(
            "
            SELECT u.id, u.kind, u.name, u.role, u.status, u.avatar_url, u.created_at,
                   u.agent_category, u.owner_user_id, u.health, u.discipline, u.what,
                   COALESCE(u.run, false) AS run, u.program, u.key_hash IS NOT NULL AS has_key,
                   $9::bool AND (EXISTS (SELECT FROM presence p WHERE p.user_id = u.id
                       AND p.until > clock_timestamp())
                   OR COALESCE(u.run, false) AND EXISTS (SELECT FROM presence p
                       WHERE p.user_id = u.owner_user_id AND p.runner
                       AND p.until > clock_timestamp())) AS online
            FROM users u
            WHERE ($1::text[] IS NULL OR u.id = ANY($1))
              AND ($2::text IS NULL OR u.kind = $2)
              AND ($3::text IS NULL OR u.owner_user_id = $3)
              AND ($4::text IS NULL OR u.status = $4)
              AND ($5::text IS NULL OR strpos(lower(u.name), $5) > 0)
              AND ($6::text IS NULL OR lower(u.discipline) = lower($6))
              AND ($7::text IS NULL OR EXISTS (
                  SELECT 1 FROM user_teams m WHERE m.user_id = u.id AND m.team_id = $7
              ))
              AND (u.role <> 'system' OR u.id = ANY($1))
              AND (NOT COALESCE(u.run, false) OR $8::bool OR u.id = ANY($1))
            ",
            &[
                &ids,
                &kind,
                &owner_id,
                &status,
                &name,
                &discipline,
                &team_id,
                &runs,
                &online,
            ],
        )
        .await?;
    // Cut before the teams and edges of each are read.
    users.sort_by(|a, b| sort::names(a.get("name"), b.get("name")));
    let limit = input["limit"]
        .as_f64()
        .map_or(if runs { users.len() } else { 500 }, |n| n as usize);
    users.truncate(limit);
    if users.is_empty() {
        return Ok(Vec::new());
    }

    let user_ids = users
        .iter()
        .map(|user| user.try_get::<_, &str>("id"))
        .collect::<Result<Vec<_>, _>>()?;
    let teams = teams_by_user(db, &user_ids).await?;
    let edges = edges_by_user(db, &user_ids).await?;

    users
        .iter()
        .zip(user_ids.iter())
        .map(|(user, &id)| {
            let mut row = json!({
                "id": id,
                "kind": user.try_get::<_, &str>("kind")?,
                "name": user.try_get::<_, &str>("name")?,
                "role": user.try_get::<_, &str>("role")?,
                "status": user.try_get::<_, &str>("status")?,
                "avatarUrl": user.try_get::<_, Option<&str>>("avatar_url")?,
                "createdAt": user.try_get::<_, &str>("created_at")?,
                "agentCategory": user.try_get::<_, Option<&str>>("agent_category")?,
                "ownerUserId": user.try_get::<_, Option<&str>>("owner_user_id")?,
                "health": user.try_get::<_, Option<&str>>("health")?,
                "discipline": user.try_get::<_, Option<&str>>("discipline")?,
                "what": user.try_get::<_, Option<&str>>("what")?,
                "run": user.try_get::<_, bool>("run")?,
                "program": user.try_get::<_, Option<&str>>("program")?,
                "hasKey": user.try_get::<_, bool>("has_key")?,
                "teams": teams.get(id).map(Vec::as_slice).unwrap_or_default(),
                "edges": edges.get(id).map(Vec::as_slice).unwrap_or_default(),
            });
            if online {
                row["runnerConnected"] = json!(user.try_get::<_, bool>("online")?);
            }
            Ok(row)
        })
        .collect()
}

async fn teams_by_user(
    db: &impl GenericClient,
    user_ids: &[&str],
) -> Result<HashMap<String, Vec<Value>>, Error> {
    let mut teams = HashMap::<String, Vec<Value>>::new();
    for row in db
        .query(
            "
            SELECT m.user_id, t.id, t.name, t.is_global, runner.user_id AS default_runner_id
            FROM user_teams m
            JOIN teams t ON t.id = m.team_id
            LEFT JOIN user_teams runner ON runner.team_id = t.id AND runner.is_default_runner
            WHERE m.user_id = ANY($1::text[])
            ORDER BY m.team_id
            ",
            &[&user_ids],
        )
        .await?
    {
        teams
            .entry(row.try_get("user_id")?)
            .or_default()
            .push(json!({
                "id": row.try_get::<_, &str>("id")?,
                "name": row.try_get::<_, &str>("name")?,
                "isGlobal": row.try_get::<_, bool>("is_global")?,
                "defaultRunnerId": row.try_get::<_, Option<&str>>("default_runner_id")?,
            }));
    }
    Ok(teams)
}

async fn edges_by_user(
    db: &impl GenericClient,
    user_ids: &[&str],
) -> Result<HashMap<String, Vec<Value>>, Error> {
    let edge_rows = db
        .query(
            "SELECT id, from_user_id, mechanism, target FROM org_edges
             WHERE from_user_id = ANY($1::text[])",
            &[&user_ids],
        )
        .await?;

    let mut discipline_users = HashMap::<String, Vec<String>>::new();
    let mut has_discipline = false;
    for row in &edge_rows {
        if row.try_get::<_, &str>("mechanism")? == "discipline" {
            has_discipline = true;
            break;
        }
    }
    if has_discipline {
        // Match the TypeScript resolver's Unicode lowercasing across the entire directory.
        for row in db
            .query(
                "SELECT id, discipline FROM users WHERE discipline <> ''",
                &[],
            )
            .await?
        {
            let discipline: &str = row.try_get("discipline")?;
            discipline_users
                .entry(discipline.to_lowercase())
                .or_default()
                .push(row.try_get("id")?);
        }
    }

    let mut edges = HashMap::<String, Vec<Value>>::new();
    for edge in edge_rows {
        let mechanism: &str = edge.try_get("mechanism")?;
        let target: &str = edge.try_get("target")?;
        let resolved_ids = if mechanism == "discipline" {
            discipline_users
                .get(&target.to_lowercase())
                .map(Vec::as_slice)
                .unwrap_or_default()
        } else {
            &[]
        };
        edges
            .entry(edge.try_get("from_user_id")?)
            .or_default()
            .push(json!({
                "id": edge.try_get::<_, &str>("id")?,
                "mechanism": mechanism,
                "target": target,
                "resolvedUserIds": resolved_ids,
            }));
    }
    Ok(edges)
}
