use crate::{changes::alone, document_rows::VISIBLE, user_links, user_teams};
use hyperidle_domain::sha::{Sha256, hex};
use hyperidle_pg::Transaction;
use serde_json::{Value, json};

pub struct Saved {
    /// Some key stopped working.
    pub revoked: bool,
    pub data: Value,
    pub topics: Vec<String>,
    pub events: Vec<crate::changes::Event>,
    /// A step after the edit itself failed: what was saved before it stays.
    pub failed: bool,
}

impl Saved {
    /// What the edit tells, to go out with its commit. Keys that stopped working lose their
    /// sockets first.
    pub fn said(self, said: &mut crate::changes::Said) {
        if self.revoked {
            said.keys();
        }
        // Documents saved in later steps push before the user event (and still push if a subsequent step failed).
        for event in self.events {
            said.event(event);
        }
        for topic in self.topics {
            said.changed(topic);
        }
    }
}

pub enum Error {
    Problems(Vec<Value>),
    Unavailable,
}

impl From<hyperidle_pg::Error> for Error {
    fn from(error: hyperidle_pg::Error) -> Self {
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
    hyperidle_domain::random::fill(&mut bytes)
        .map_err(|e| unavailable(format!("new_key randomness failed: {e}")))?;
    let mut key = String::with_capacity(64);
    for byte in bytes {
        write!(key, "{byte:02x}").unwrap();
    }
    let hash = hex(Sha256::digest(key.as_bytes()));
    Ok((key, hash))
}

struct Edit<'a> {
    tx: &'a Transaction<'a>,
    actor: &'a str,
    now: &'a str,
    topics: Vec<String>,
    events: Vec<crate::changes::Event>,
}

impl Edit<'_> {
    /// Appends the `changes` row inside the user's transaction; its live updates,
    /// follows and workflow events are emitted only if the later steps all succeed.
    async fn insert_change(
        &self,
        id: &str,
        before: Option<Value>,
        after: Value,
    ) -> Result<crate::changes::Change, Error> {
        let kind = if before.is_none() {
            "created"
        } else {
            "changed"
        };
        crate::changes::append(
            "user", id, self.tx, self.actor, self.now, kind, before, after,
        )
        .await
        .map_err(|_| Error::Unavailable)
    }

    async fn emit_change(&mut self, change: crate::changes::Change) -> Result<(), Error> {
        let event = crate::changes::notify(self.tx, change, None)
            .await
            .map_err(|_| Error::Unavailable)?;
        self.events.push(event);
        Ok(())
    }

    /// The identity document, the retired agent's documents and the new key,
    /// each saved on its own. The first that fails ends the edit.
    async fn later(
        &mut self,
        id: &str,
        kind: &str,
        name: &str,
        v: &Value,
        creating: bool,
    ) -> Result<Later, hyperidle_pg::Error> {
        let mut later = Later::default();
        if let Some(body) = v.get("identity")
            && alone(self.tx, self.identity(id, kind, name, body))
                .await?
                .is_err()
        {
            later.failed = true;
            return Ok(later);
        }
        if !creating && kind == "ai" && v["status"] == "retired" {
            let sql = format!(
                "SELECT d.id FROM documents d WHERE d.parent_kind='agent' AND d.parent_id=$2
                 AND {VISIBLE} ORDER BY d.position,d.title LIMIT 200"
            );
            for row in self.tx.query(&sql, &[&self.actor, &id]).await? {
                let edit = json!({"id":row.get::<_, &str>(0),"status":"archived"});
                // One that may not be archived is left as it is.
                if matches!(
                    alone(self.tx, self.document(edit)).await?,
                    Err(Error::Unavailable)
                ) {
                    later.failed = true;
                    return Ok(later);
                }
            }
        }
        if !creating && v["key"] == "new" {
            match alone(self.tx, rotate_key(self.tx, id, self.now)).await? {
                Ok((key, revoked, topics)) => {
                    later.key = Some(key);
                    later.revoked = revoked;
                    self.topics.extend(topics);
                }
                Err(_) => later.failed = true,
            }
        }
        Ok(later)
    }

    /// Writes the identity document the first time only: a person's edit is theirs.
    async fn identity(
        &mut self,
        id: &str,
        kind: &str,
        name: &str,
        body: &Value,
    ) -> Result<(), Error> {
        if self
            .tx
            .query_opt(
                "SELECT FROM documents WHERE parent_kind='agent' AND parent_id=$1 AND slot='agent_file'",
                &[&id],
            )
            .await?
            .is_some()
        {
            return Ok(());
        }
        let title = if kind == "ai" {
            format!("{name} — identity")
        } else {
            format!("About {name}")
        };
        self.document(json!({
            "id":format!("doc_af_{id}"),"title":title,"body":body.as_str().unwrap_or_default(),
            "slot":"agent_file","status":"active","scopeKind":"user","scopeId":id,
            "parent":{"kind":"agent","id":id}
        }))
        .await
    }

    async fn document(&mut self, input: Value) -> Result<(), Error> {
        let (_, events) =
            crate::document_edit::save(self.tx, self.actor, &input, &Value::Null, self.now, true)
                .await
                .map_err(|error| match error {
                    crate::changes::Error::Unavailable => Error::Unavailable,
                    crate::changes::Error::Problems(p) => Error::Problems(p),
                })?;
        self.events.extend(events);
        Ok(())
    }
}

#[derive(Default)]
struct Later {
    key: Option<String>,
    revoked: bool,
    failed: bool,
}

/// The newest key wins: whoever held the old one is stopped.
async fn rotate_key(
    tx: &Transaction<'_>,
    id: &str,
    now: &str,
) -> Result<(String, bool, Vec<String>), Error> {
    let (key, hash) = new_key()?;
    let had_key: bool = tx
        .query_one(
            "UPDATE users SET key_hash=$2 WHERE id=$1 RETURNING old.key_hash IS NOT NULL",
            &[&id, &hash],
        )
        .await?
        .get(0);
    let mut topics = Vec::new();
    if had_key {
        topics = crate::sessions::stop_agents(tx, &[id.to_owned()], now).await?;
    }
    Ok((key, had_key, topics))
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
            .query_opt("SELECT id FROM users WHERE id=$1 FOR NO KEY UPDATE", &[&id])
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
        crate::directory::rows(tx, &json!({"ids":[id]}), false)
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
    // Only these name a team; no other edit reads or changes who is in one.
    let joins = creating || v.get("teams").is_some() || v.get("defaultRunnerFor").is_some();
    if joins {
        let problems = user_teams::validate(tx, actor, id, v, creating).await?;
        if !problems.is_empty() {
            return Err(Error::Problems(problems));
        }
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
        topics: vec![],
        events: vec![],
    };
    if creating {
        insert(tx, id, v, now).await?;
    }
    let (teams, released) = if joins {
        user_teams::apply(tx, id, v, now, creating).await?
    } else {
        Default::default()
    };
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
    if !creating && v["key"] == "new" {
        after["keyRotated"] = true.into();
    }
    let mut revoked = !released.is_empty();
    if revoked {
        edit.topics
            .extend(crate::sessions::stop_agents(tx, &released, now).await?);
    }
    let main_change = if creating {
        let created = json!({
            "kind": kind, "name": v["name"],
            "role": v["role"].as_str().unwrap_or(if kind=="human"{"member"}else{"agent"}),
            "status": v["status"].as_str().unwrap_or("active"),
            "teamIds": teams, "ownerUserId": v["ownerUserId"]
        });
        Some(edit.insert_change(id, None, created).await?)
    } else if after != json!({}) {
        Some(edit.insert_change(id, Some(before), after).await?)
    } else {
        None
    };
    let name = v["name"]
        .as_str()
        .or_else(|| old["name"].as_str())
        .ok_or_else(|| unavailable("edit_user: stored user missing name"))?;
    let later = edit.later(id, kind, name, v, creating).await?;
    revoked |= later.revoked;
    // Build the response before commit so a failed read can't hide a successful rotation.
    let mut data = Value::Null;
    if !later.failed {
        if let Some(change) = main_change {
            edit.emit_change(change).await?;
        }
        data = crate::profile::open(tx, if creating { id } else { actor }, Some(id), false)
            .await?
            .ok_or_else(|| unavailable("edit_user: saved user missing from profile"))?;
        if let Some(key) = later.key {
            data["key"] = key.into();
        }
    }
    Ok(Saved {
        revoked,
        data,
        topics: edit.topics,
        events: edit.events,
        failed: later.failed,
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

    #[test]
    fn only_a_first_heading_that_is_the_title_is_taken_off() {
        for (body, left) in [
            ("# How we onboard\r\n\r\nBody text", "Body text"),
            ("# How we onboard ##\n\nBody text", "Body text"),
            ("\nHow we onboard\n==============\n\nBody text", "Body text"),
            ("# How we onboard", ""),
        ] {
            assert_eq!(strip_leading_title_heading(body, "How we onboard"), left);
        }
        for kept in [
            "# HOW WE ONBOARD\n\nBody text",
            "Body text\n\n# How we onboard",
            "    # How we onboard",
        ] {
            assert_eq!(strip_leading_title_heading(kept, "How we onboard"), kept);
        }
    }
}
