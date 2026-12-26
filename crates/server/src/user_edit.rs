use crate::{user_links, user_teams};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_postgres::Transaction;

pub struct Saved {
    pub revoked: Vec<String>,
    pub data: Value,
    pub notices: Vec<(String, String)>,
    pub topics: Vec<String>,
}

pub enum Error {
    Problems(Vec<Value>),
    Unavailable,
}

impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
        crate::log_cause(&error);
        Self::Unavailable
    }
}

fn problem(code: &str, message: &str, path: &str) -> Error {
    Error::Problems(vec![json!({"code":code,"message":message,"path":path})])
}

const FIELDS: [&str; 7] = [
    "name",
    "role",
    "avatarUrl",
    "status",
    "health",
    "discipline",
    "what",
];

async fn check_edit(
    tx: &Transaction<'_>,
    actor: &str,
    id: &str,
    old: &Value,
    v: &Value,
) -> Result<(), Error> {
    let human = old["kind"] == "human";
    let system = old["role"] == "system";
    if human && actor != id && (v.get("name").is_some() || v.get("avatarUrl").is_some()) {
        return Err(problem(
            "own_profile_only",
            "Only this person may change their own name or avatar.",
            "name",
        ));
    }
    if v["status"] == "retired" && (human || system) {
        return Err(problem(
            "cannot_retire",
            "A person or a system agent cannot be retired.",
            "status",
        ));
    }
    if v.get("inbox").is_some() && actor != id {
        return Err(problem(
            "yourself_only",
            "Your inbox is edited on your own view only.",
            "inbox",
        ));
    }
    if v.get("key").is_some() {
        if old["kind"] != "ai" || system {
            return Err(problem(
                "agents_only",
                "Only an agent is given a key here; a person gets theirs by signing in.",
                "key",
            ));
        }
        let owner = &old["ownerUserId"];
        if owner!=actor && (!owner.is_null() || tx.query_opt(
            "SELECT 1 FROM user_teams a JOIN user_teams b USING(team_id) WHERE a.user_id=$1 AND b.user_id=$2 LIMIT 1",
            &[&actor,&id]).await?.is_none()) {
            return Err(problem("not_assigned_to_you","Only the person this agent works for, or someone in its team, may give it a key.","key"))
        }
    }
    Ok(())
}

async fn insert(tx: &Transaction<'_>, id: &str, v: &Value, now: &str) -> Result<(), Error> {
    let human = v["kind"] == "human";
    let role = v["role"]
        .as_str()
        .unwrap_or(if human { "member" } else { "agent" });
    let category = (!human).then(|| {
        v["agentCategory"]
            .as_str()
            .unwrap_or(if v.get("ownerUserId").is_some() {
                "individual"
            } else {
                "team"
            })
    });
    tx.execute("INSERT INTO users (id,kind,name,role,status,avatar_url,created_at,agent_category,owner_user_id,health,discipline,what,run)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13)",
        &[&id,&v["kind"].as_str(),&v["name"].as_str(),&role,&v["status"].as_str().unwrap_or("active"),
          &v["avatarUrl"].as_str(),&now,&category,&v["ownerUserId"].as_str(),&v["health"].as_str(),&v["discipline"].as_str(),&v["what"].as_str(),&(v["run"]==true)]).await?;
    Ok(())
}

async fn update(
    tx: &Transaction<'_>,
    id: &str,
    old: &Value,
    v: &Value,
    actor: &str,
    now: &str,
) -> Result<(), Error> {
    let field = |name: &str| v.get(name).unwrap_or(&old[name]).as_str();
    tx.execute("UPDATE users SET name=$2,role=$3,avatar_url=$4,status=$5,health=$6,discipline=$7,what=$8 WHERE id=$1",
        &[&id,&field("name"),&field("role"),&field("avatarUrl"),&field("status"),&field("health"),&field("discipline"),&field("what")]).await?;
    if ["name", "what", "discipline"]
        .iter()
        .any(|&k| v.get(k).is_some_and(|x| x != &old[k]))
    {
        tx.execute("UPDATE plugin_contributions SET detached_at=$2, detached_by=$3 WHERE kind='agent' AND entity_id=$1",&[&id,&now,&actor]).await?;
    }
    Ok(())
}

fn unavailable(cause: impl std::fmt::Display) -> Error {
    crate::log_unexpected(cause);
    Error::Unavailable
}

pub(super) fn new_key() -> Result<(String, String), Error> {
    use std::fmt::Write;
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|e| unavailable(format!("new_key randomness failed: {e}")))?;
    let mut key = String::with_capacity(64);
    for byte in bytes {
        write!(key, "{byte:02x}").unwrap();
    }
    let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
    Ok((key, hash))
}

struct Edit<'a> {
    tx: &'a Transaction<'a>,
    actor: &'a str,
    now: &'a str,
    notices: Vec<(String, String)>,
    topics: Vec<String>,
}

impl Edit<'_> {
    fn push_topic(&mut self, topic: String) {
        if !self.topics.contains(&topic) {
            self.topics.push(topic);
        }
    }

    async fn change(
        &mut self,
        object: &str,
        id: &str,
        before: Option<Value>,
        after: Value,
    ) -> Result<(), Error> {
        let kind = if before.is_none() {
            "created"
        } else {
            "changed"
        };
        let event = crate::changes::record_at(
            object, id, self.tx, self.actor, self.now, kind, before, after, None,
        )
        .await
        .map_err(|err| match err {
            crate::changes::Error::Unavailable => Error::Unavailable,
            crate::changes::Error::Problems(_) => {
                unavailable("user change recording refused unexpectedly")
            }
        })?;
        self.notices.extend(event.notices);
        self.push_topic(format!("{object}:{id}"));
        self.push_topic(format!("{object}s"));
        Ok(())
    }

    async fn documents(
        &mut self,
        id: &str,
        kind: &str,
        name: &str,
        v: &Value,
        creating: bool,
    ) -> Result<(), Error> {
        if let Some(value) = v.get("identity") {
            let title = if kind == "ai" {
                format!("{name} — identity")
            } else {
                format!("About {name}")
            };
            let doc = format!("doc_af_{id}");
            let body = strip_leading_title_heading(value.as_str().unwrap_or_default(), &title);
            let row=self.tx.query_opt(
                "INSERT INTO documents (id,title,body,format,status,slot,scope_kind,scope_id,parent_kind,parent_id,version,updated_by,created_at,updated_at,position)
                SELECT $1,$2,$3,'markdown','active','agent_file','user',$4,'agent',$4,1,$5,$6,$6,
                  (SELECT coalesce(max(position)+1,0) FROM documents WHERE parent_kind='agent' AND parent_id=$4)
                WHERE NOT EXISTS (SELECT FROM documents WHERE parent_kind='agent' AND parent_id=$4 AND slot='agent_file') RETURNING position",
                &[&doc,&title,&body,&id,&self.actor,&self.now]).await?;
            if let Some(row) = row {
                self.tx
                    .execute(
                        "UPDATE plugin_contributions SET detached_at=$2, detached_by=$3 WHERE kind='document' AND entity_id=$1",
                        &[&doc, &self.now, &self.actor],
                    )
                    .await?;
                self.change("document",&doc,None,json!({
                    "id":doc,"title":title,"body":body,"format":"markdown","status":"active","slot":"agent_file",
                    "scopeKind":"user","scopeId":id,"parentKind":"agent","parentId":id,"updatedBy":self.actor,
                    "position":row.try_get::<_,i32>(0)?,"discipline":null,"icon":null
                })).await?;
            }
        }
        if !creating && kind == "ai" && v["status"] == "retired" {
            let rows = self
                .tx
                .query(
                    "SELECT id,status,updated_by FROM documents
                     WHERE parent_kind='agent' AND parent_id=$1 AND status<>'archived'
                       AND (scope_kind<>'user' OR slot<>'ordinary' OR scope_id=$2
                            OR EXISTS(SELECT 1 FROM users u WHERE u.id=scope_id AND u.owner_user_id=$2))
                     ORDER BY position,title
                     FOR UPDATE",
                    &[&id, &self.actor],
                )
                .await?;
            if !rows.is_empty() {
                let ids: Vec<&str> = rows
                    .iter()
                    .map(|row| row.try_get(0))
                    .collect::<Result<_, _>>()?;
                self.tx
                    .execute(
                        "UPDATE documents SET status='archived',version=version+1,updated_by=$2,updated_at=$3
                         WHERE id=ANY($1)",
                        &[&ids, &self.actor, &self.now],
                    )
                    .await?;
                for row in rows {
                    let doc: &str = row.try_get(0)?;
                    let mut before = json!({"id":doc,"status":row.try_get::<_,&str>(1)?});
                    let mut after = json!({"id":doc,"status":"archived"});
                    let previous: &str = row.try_get(2)?;
                    if previous != self.actor {
                        before["updatedBy"] = previous.into();
                        after["updatedBy"] = self.actor.into();
                    }
                    self.change("document", doc, Some(before), after).await?;
                }
            }
        }
        Ok(())
    }
}

fn split_line(s: &str) -> (&str, &str) {
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\r' {
            let next = if bytes.get(i + 1) == Some(&b'\n') {
                i + 2
            } else {
                i + 1
            };
            return (&s[..i], &s[next..]);
        }
        if b == b'\n' {
            return (&s[..i], &s[i + 1..]);
        }
    }
    (s, "")
}

fn skip_blank_lines(mut s: &str) -> &str {
    loop {
        let (line, rest) = split_line(s);
        if line.len() == s.len() {
            return s;
        }
        if line.bytes().all(|b| b == b' ' || b == b'\t') {
            s = rest;
        } else {
            return s;
        }
    }
}

pub(crate) fn strip_leading_title_heading<'a>(body: &'a str, title: &str) -> &'a str {
    if title.is_empty() {
        return body;
    }
    let rest = skip_blank_lines(body);
    let (first, after_first) = split_line(rest);
    if let Some(after_hash) = first.strip_prefix('#') {
        let trimmed_start = after_hash.trim_start_matches([' ', '\t']);
        if trimmed_start.len() < after_hash.len() {
            let trimmed_end = trimmed_start.trim_end_matches([' ', '\t']);
            let heading = match trimmed_end.trim_end_matches('#') {
                without_hashes
                    if without_hashes.len() < trimmed_end.len()
                        && without_hashes.ends_with([' ', '\t']) =>
                {
                    without_hashes.trim_end_matches([' ', '\t'])
                }
                _ => trimmed_end,
            };
            if heading.trim() == title.trim() {
                return skip_blank_lines(after_first);
            }
            return body;
        }
    }
    if !first.is_empty() && after_first.len() < rest.len() - first.len() {
        let (second, after_second) = split_line(after_first);
        let underline = second.trim_matches([' ', '\t']);
        if !underline.is_empty() && underline.bytes().all(|b| b == b'=') {
            if first.trim() == title.trim() {
                return skip_blank_lines(after_second);
            }
            return body;
        }
    }
    body
}

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    v: &Value,
    now: &str,
) -> Result<Saved, Error> {
    let creating = v.get("id").is_none();
    let id = if let Some(id) = v["id"].as_str() {
        if tx
            .query_opt("SELECT id FROM users WHERE id=$1 FOR UPDATE", &[&id])
            .await?
            .is_none()
        {
            return Err(problem(
                "not_found",
                &format!("No user with id '{id}'."),
                "id",
            ));
        }
        id.to_owned()
    } else {
        tx.query_one("SELECT gen_random_uuid()::text", &[])
            .await?
            .try_get::<_, String>(0)?
    };
    let id = id.as_str();
    let old = if creating {
        Value::Null
    } else {
        crate::directory::rows(tx, &json!({"ids":[id]}))
            .await?
            .pop()
            .ok_or_else(|| unavailable("edit_user: existing user missing from directory"))?
    };
    let kind = if creating { &v["kind"] } else { &old["kind"] }
        .as_str()
        .ok_or_else(|| unavailable("edit_user: stored user missing kind"))?;
    let touches = |section: &str| {
        v[section].as_object().is_some_and(|o| {
            o.values()
                .any(|a| a.as_array().is_some_and(|items| !items.is_empty()))
        })
    };
    if kind != "human"
        && (if creating {
            v["follows"]["add"]
                .as_array()
                .is_some_and(|a| !a.is_empty())
        } else {
            touches("follows")
        })
    {
        return Err(problem(
            "person_only",
            "Follows belong to people, not agents.",
            "follows",
        ));
    }
    if !creating {
        check_edit(tx, actor, id, &old, v).await?;
    }
    let problems = user_teams::validate(tx, actor, id, v, creating).await?;
    if !problems.is_empty() {
        return Err(Error::Problems(problems));
    }
    if let Some(p) = user_links::validate(tx, id, v).await? {
        return Err(Error::Problems(vec![p]));
    }
    let mut edit = Edit {
        tx,
        actor: if creating && actor.is_empty() {
            id
        } else {
            actor
        },
        now,
        notices: vec![],
        topics: vec![],
    };
    if creating {
        insert(tx, id, v, now).await?;
    }
    let (teams, mut released) = user_teams::apply(tx, id, v, now, creating).await?;
    let mut before = json!({});
    let mut after = json!({});
    if !creating {
        for k in FIELDS {
            if let Some(value) = v.get(k) {
                before[k] = old[k].clone();
                after[k] = value.clone();
            }
        }
        if after != json!({}) {
            update(tx, id, &old, v, actor, now).await?;
        }
        if v.get("teams").is_some() {
            before["teamIds"] = Value::Array(
                old["teams"]
                    .as_array()
                    .ok_or_else(|| unavailable("edit_user: stored user teams not an array"))?
                    .iter()
                    .map(|t| t["id"].clone())
                    .collect(),
            );
            after["teamIds"] = json!(teams);
        }
        if let Some(team) = v.get("defaultRunnerFor") {
            after["defaultRunner"] = json!({"teamId":team,"userId":id});
        }
        for k in ["edges", "follows"] {
            if touches(k) {
                after[k] = true.into();
            }
        }
    }
    user_links::apply(tx, id, v, now).await?;
    let key = if !creating && v["key"] == "new" {
        after["keyRotated"] = true.into();
        let (key, hash) = new_key()?;
        let old: Option<String> = tx
            .query_one(
                "UPDATE users SET key_hash=$2 WHERE id=$1 RETURNING old.key_hash",
                &[&id, &hash],
            )
            .await?
            .get(0);
        if let Some(old) = old {
            released.push((id.to_owned(), old));
        }
        Some(key)
    } else {
        None
    };
    let (ids, revoked): (Vec<_>, Vec<_>) = released.into_iter().unzip();
    if !ids.is_empty() {
        edit.topics
            .extend(crate::sessions::stop_agents(tx, &ids, now).await?);
    }
    if creating {
        let created = json!({
            "kind": kind, "name": v["name"],
            "role": v["role"].as_str().unwrap_or(if kind=="human"{"member"}else{"agent"}),
            "status": v["status"].as_str().unwrap_or("active"),
            "teamIds": teams, "ownerUserId": v["ownerUserId"]
        });
        edit.change("user", id, None, created).await?;
    } else if after != json!({}) {
        edit.change("user", id, Some(before), after).await?;
    } else if v["inbox"]["seen"] == "all" || touches("inbox") {
        edit.push_topic(format!("user:{id}"));
    }
    let name = v["name"]
        .as_str()
        .or_else(|| old["name"].as_str())
        .ok_or_else(|| unavailable("edit_user: stored user missing name"))?;
    edit.documents(id, kind, name, v, creating).await?;
    // Build the response before commit so a failed read can't hide a successful rotation.
    let mut data = crate::profile::open(tx, if creating { id } else { actor }, Some(id), false)
        .await?
        .ok_or_else(|| unavailable("edit_user: saved user missing from profile"))?;
    if let Some(key) = key {
        data["key"] = key.into();
    }
    Ok(Saved {
        revoked,
        data,
        notices: edit.notices,
        topics: edit.topics,
    })
}

#[cfg(test)]
mod tests {
    use super::strip_leading_title_heading;

    #[test]
    fn strips_matching_atx_and_setext_title_headings() {
        assert_eq!(
            strip_leading_title_heading("# Bot — identity\n\nBody", "Bot — identity"),
            "Body"
        );
        assert_eq!(
            strip_leading_title_heading(
                "\r\n  \r\n# Bot — identity ### \r\n\r\nBody",
                "Bot — identity"
            ),
            "Body"
        );
        assert_eq!(
            strip_leading_title_heading("About Ada\n===\n\nBio", "About Ada"),
            "Bio"
        );
        assert_eq!(
            strip_leading_title_heading("# Other Title\n\nBody", "Bot — identity"),
            "# Other Title\n\nBody"
        );
        assert_eq!(
            strip_leading_title_heading("## Bot — identity\n\nBody", "Bot — identity"),
            "## Bot — identity\n\nBody"
        );
        assert_eq!(
            strip_leading_title_heading("# Bot — identity#\n\nBody", "Bot — identity"),
            "# Bot — identity#\n\nBody"
        );
    }
}
