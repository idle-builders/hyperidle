use crate::{
    changes::{Error, Event, Saved, alone, problem},
    plugin_files::Fetched,
    plugin_parts as parts, plugins,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::time::SystemTime;
use tokio_postgres::Transaction;

struct Edit<'a, 'b> {
    tx: &'a Transaction<'b>,
    actor: &'a str,
    id: &'a str,
    team: &'a str,
    now: String,
    at: SystemTime,
    events: Vec<Event>,
}
fn fail(code: &str, message: impl Into<String>) -> Error {
    problem(json!({"code":code,"message":message.into()}))
}
impl Edit<'_, '_> {
    async fn view(&self) -> Result<Value, Error> {
        plugins::installed(self.tx, self.actor)
            .await?
            .into_iter()
            .find(|v| v["id"] == self.id)
            .ok_or_else(|| crate::changes::unavailable("edit_plugin: saved plugin missing"))
    }
    async fn save_document(&mut self, input: Value) -> Result<(), Error> {
        let saved =
            crate::document_edit::save(self.tx, self.actor, &input, &Value::Null, &self.now, true)
                .await?;
        self.events.extend(saved.events);
        Ok(())
    }
    async fn document(&mut self, input: Value) -> Result<(), Error> {
        self.save_document(input).await.map_err(|e| match e {
            Error::Problems(p) => {
                crate::changes::unavailable(format!("edit_plugin: document write refused: {p:?}"))
            }
            other => other,
        })
    }
    async fn live(&mut self, kind: &str, key: &str, live: bool, forget: bool) -> Result<(), Error> {
        match kind {
            "agent" => {
                self.tx.execute("UPDATE users SET status=CASE WHEN $2 THEN 'active' ELSE 'inactive' END WHERE id=$1 AND kind='ai'",&[&key,&live]).await?;
                self.events.push(Event::agent(key, &self.now));
            }
            "workflow" if forget => {
                self.tx
                    .execute("DELETE FROM workflows WHERE id=$1", &[&key])
                    .await?;
            }
            "workflow" => {
                self.tx
                    .execute(
                        "UPDATE workflows SET paused=$2,updated_at=$3,seq=DEFAULT WHERE id=$1",
                        &[&key, &!live, &self.now],
                    )
                    .await?;
            }
            "document" => {
                let status = if live { "active" } else { "archived" };
                if self
                    .tx
                    .query_opt(
                        &format!(
                            "SELECT 1 FROM documents d WHERE d.id=$2 AND {}",
                            crate::document_rows::VISIBLE
                        ),
                        &[&self.actor, &key],
                    )
                    .await?
                    .is_some()
                {
                    self.document(json!({"id":key,"status":status})).await?;
                }
            }
            other => {
                return Err(crate::changes::unavailable(format!(
                    "edit_plugin: unknown stored contribution kind {other:?}"
                )));
            }
        }
        Ok(())
    }
    async fn workflow(
        &self,
        m: &Value,
        w: &Value,
        key: &str,
        restore: bool,
        paused: bool,
    ) -> Result<(), Error> {
        let agent = parts::agent(
            m["name"].as_str().unwrap(),
            w["agentId"].as_str().unwrap(),
            self.team,
        );
        let who = json!({"type":"agent","agentId":agent}).to_string();
        let event = w["event"].as_str();
        let schedule = w["schedule"].as_str();
        let filter = w["filter"].as_str();
        let inserted = if restore {
            0
        } else {
            self.tx.execute("INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$5) ON CONFLICT(id) DO NOTHING",&[&key,&self.team,&w["name"].as_str(),&paused,&self.now]).await?
        };
        if !restore && inserted == 0 {
            if self
                .tx
                .query_opt(
                    "SELECT 1 FROM plugin_contributions WHERE plugin_id=$1 AND kind='workflow' AND entity_id=$2 AND detached_at IS NOT NULL LIMIT 1",
                    &[&self.id, &key],
                )
                .await?
                .is_some()
            {
                return Ok(());
            }
            if self
                .tx
                .query_opt(
                    "SELECT 1 FROM workflow_steps WHERE id=$1 AND workflow_id=$1 AND who::jsonb=$2::text::jsonb AND event IS NOT DISTINCT FROM $3 AND schedule IS NOT DISTINCT FROM $4 AND filter IS NOT DISTINCT FROM $5 AND NOT EXISTS (SELECT 1 FROM workflow_steps WHERE workflow_id=$1 AND id<>$1) LIMIT 1",
                    &[&key, &who, &event, &schedule, &filter],
                )
                .await?
                .is_some()
            {
                self.tx
                    .execute(
                        "UPDATE workflows SET paused=$2,updated_at=$3,seq=DEFAULT WHERE id=$1",
                        &[&key, &paused, &self.now],
                    )
                    .await?;
                return Ok(());
            }
        }
        let next = schedule
            .map(|s| {
                crate::cron::next_run(s, self.at)
                    .map(crate::timestamp)
                    .map_err(|e| crate::changes::unavailable(format!("edit_plugin: {e:?}")))
            })
            .transpose()?;
        self.tx
            .execute(
                "DELETE FROM workflow_steps WHERE workflow_id=$1 AND id<>$1",
                &[&key],
            )
            .await?;
        self.tx.execute("INSERT INTO workflow_steps(id,workflow_id,position,who,event,schedule,filter,next_run_at,created_at,updated_at) VALUES($1,$1,0,$2,$3,$4,$5,$6,$7,$7) ON CONFLICT(id) DO UPDATE SET position=0,who=$2,event=$3,schedule=$4,filter=$5,next_run_at=$6,updated_at=$7 WHERE workflow_steps.workflow_id=$1",&[&key,&who,&event,&schedule,&filter,&next,&self.now]).await?;
        if restore || inserted == 0 {
            self.tx
                .execute(
                    "UPDATE workflows SET paused=$2,updated_at=$3,seq=DEFAULT WHERE id=$1",
                    &[&key, &paused, &self.now],
                )
                .await?;
        }
        Ok(())
    }
    /// The plugin's own row. It stays even when what the plugin adds cannot be written.
    async fn record(&self, s: &Fetched, source: &Value) -> Result<(), Error> {
        if self
            .tx
            .query_opt(
                "SELECT 1 FROM teams WHERE id=$1 FOR KEY SHARE",
                &[&self.team],
            )
            .await?
            .is_none()
        {
            return Err(problem(json!({
                "code": "unknown_team",
                "message": format!("No team \"{}\" to install the plugin for.", self.team),
                "path": "source.scope.teamId",
            })));
        }
        let m = &s.manifest;
        let name = m["name"].as_str().unwrap();
        self.tx.execute("INSERT INTO plugins(id,name,version,description,state,installed_by,installed_at,updated_at,scope_kind,scope_team_id,source_kind,source_address,manifest,mcp_servers)
 VALUES($1,$2,$3,$4,'enabled',$5,$6,$6,'team',$7,$8,$9,$10,$11)
 ON CONFLICT(id) DO UPDATE SET version=$3,description=$4,state='enabled',installed_by=$5,updated_at=$6,disabled_at=NULL,removed_at=NULL,source_kind=$8,source_address=$9,manifest=$10,mcp_servers=$11",
 &[&self.id,&name,&m["version"].as_str(),&m["description"].as_str(),&self.actor,&self.now,&self.team,&source["kind"].as_str(),&s.address,&s.stored,&s.mcp]).await?;
        Ok(())
    }
    async fn install(&mut self, s: &Fetched) -> Result<(), Error> {
        let m = &s.manifest;
        let name = m["name"].as_str().unwrap();
        let mut keep = Vec::new();
        for a in m["agents"].as_array().unwrap() {
            let key = parts::agent(name, a["id"].as_str().unwrap(), self.team);
            if self.tx.execute("INSERT INTO users(id,name,kind,role,discipline,what,status,agent_category,created_at) VALUES($1,$2,'ai','agent',$3,$4,'active',$5,$6) ON CONFLICT(id) DO NOTHING",&[&key,&a["name"].as_str(),&a["discipline"].as_str(),&a["what"].as_str(),&a["agentCategory"].as_str(),&self.now]).await?==1{
                self.tx.execute("INSERT INTO user_teams(user_id,team_id) VALUES($1,$2)",&[&key,&self.team]).await?;
            }
            self.live("agent", &key, true, false).await?;
            keep.push(("agent", key));
        }
        for w in m["workflows"].as_array().unwrap() {
            let key = parts::workflow(name, w["id"].as_str().unwrap(), self.team);
            self.workflow(m, w, &key, false, false).await?;
            keep.push(("workflow", key));
        }
        let docs = parts::documents(m, self.team);
        for d in &docs {
            keep.push(("document", d["id"].as_str().unwrap().to_owned()));
        }
        // Identify stale contributions by (kind, entity_id) and retire non-documents before
        // touching documents or plugin_contributions so lock order stays plugins -> users/workflows
        // -> documents(104730) -> plugin_contributions.
        let kept: HashSet<(&str, &str)> = keep.iter().map(|(k, id)| (*k, id.as_str())).collect();
        let mut stale_ids = Vec::new();
        let mut stale_non_docs = Vec::new();
        let mut stale_docs = Vec::new();
        for row in self
            .tx
            .query(
                "SELECT id,kind,entity_id FROM plugin_contributions WHERE plugin_id=$1 ORDER BY seq",
                &[&self.id],
            )
            .await?
        {
            let cid: String = row.try_get(0)?;
            let kind: String = row.try_get(1)?;
            let key: String = row.try_get(2)?;
            if !kept.contains(&(kind.as_str(), key.as_str())) {
                stale_ids.push(cid);
                if kind == "document" {
                    stale_docs.push(key);
                } else {
                    stale_non_docs.push((kind, key));
                }
            }
        }
        for (kind, key) in stale_non_docs {
            self.live(&kind, &key, false, true).await?;
        }
        for mut d in docs {
            let key = d["id"].as_str().unwrap().to_owned();
            if let Some(old) = self
                .tx
                .query_opt(
                    &format!(
                        "SELECT status,scope_kind,scope_id FROM documents d WHERE d.id=$2 AND {}",
                        crate::document_rows::VISIBLE
                    ),
                    &[&self.actor, &key],
                )
                .await?
            {
                let status = old.try_get::<_, &str>(0)?;
                let scope_changed = d["scopeKind"] != old.try_get::<_, &str>(1)?
                    || d["scopeId"].as_str() != old.try_get::<_, Option<&str>>(2)?;
                if status == "archived" {
                    self.document(json!({"id":key,"status":"active"})).await?;
                }
                if scope_changed {
                    self.document(json!({
                        "id": key,
                        "scopeKind": d["scopeKind"],
                        "scopeId": d["scopeId"],
                    }))
                    .await?;
                } else if status != "active" && status != "archived" {
                    self.document(json!({"id":key,"status":"active"})).await?;
                }
            } else {
                d["status"] = json!("active");
                d["parent"] = if d["parentKind"].is_null() {
                    Value::Null
                } else {
                    json!({"kind":d["parentKind"],"id":d["parentId"]})
                };
                d.as_object_mut().unwrap().retain(|k, v| {
                    k != "parentKind" && k != "parentId" && (k != "discipline" || !v.is_null())
                });
                self.document(d).await?;
            }
        }
        for key in stale_docs {
            self.live("document", &key, false, true).await?;
        }
        for (kind, key) in keep {
            let cid = format!("pc_{}_{}_{key}", &kind[..1], self.id);
            self.tx.execute("INSERT INTO plugin_contributions(id,plugin_id,kind,entity_id,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",&[&cid,&self.id,&kind,&key,&self.now]).await?;
        }
        if !stale_ids.is_empty() {
            self.tx
                .execute(
                    "DELETE FROM plugin_contributions WHERE plugin_id=$1 AND id=ANY($2)",
                    &[&self.id, &stale_ids],
                )
                .await?;
        }
        Ok(())
    }
    async fn restore(&mut self, key: &str, paused: bool) -> Result<(), Error> {
        let kind = self
            .tx
            .query_opt(
                "SELECT kind FROM plugin_contributions WHERE plugin_id=$1 AND entity_id=$2 LIMIT 1",
                &[&self.id, &key],
            )
            .await?
            .ok_or_else(|| {
                fail(
                    "unknown_contribution",
                    format!("Plugin \"{}\" did not contribute \"{key}\".", self.id),
                )
            })?
            .try_get::<_, String>(0)?;
        let stored = self
            .tx
            .query_one("SELECT manifest FROM plugins WHERE id=$1", &[&self.id])
            .await?
            .try_get::<_, Option<String>>(0)?
            .ok_or_else(||fail("no_install_path","This plugin has no recorded install path — it was installed before restore was supported, or on a server not configured with a plugins directory. Reinstall the plugin to enable restore."))?;
        let id = self.id;
        let missing = || {
            fail(
                "source_not_found",
                if kind == "document" {
                    format!(
                        "Source for \"{key}\" not found under {}. The plugin install may be corrupted.",
                        id
                    )
                } else {
                    format!("The plugin no longer declares \"{key}\" under {}.", id)
                },
            )
        };
        // Empty where the files of an older install could not be read.
        let m: Value = tokio::task::spawn_blocking(move || serde_json::from_str(&stored))
            .await
            .map_err(|e| {
                crate::changes::unavailable(format!("edit_plugin: manifest task failed: {e}"))
            })?
            .map_err(|_| missing())?;
        let name = m["name"].as_str().unwrap();
        match kind.as_str() {
            "document" => {
                let body = parts::source(&m, self.team, key).ok_or_else(missing)?;
                self.save_document(json!({"id":key,"body":body}))
                    .await
                    .map_err(|e| match e {
                        Error::Problems(p) => fail(
                            "restore_failed",
                            p.iter()
                                .filter_map(|x| x["message"].as_str())
                                .collect::<Vec<_>>()
                                .join("; "),
                        ),
                        other => other,
                    })?;
            }
            "agent" => {
                let a = m["agents"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|a| parts::agent(name, a["id"].as_str().unwrap(), self.team) == key)
                    .ok_or_else(missing)?;
                self.tx
                    .execute(
                        "UPDATE users SET name=$2,discipline=$3,what=$4 WHERE id=$1",
                        &[
                            &key,
                            &a["name"].as_str(),
                            &a["discipline"].as_str(),
                            &a["what"].as_str(),
                        ],
                    )
                    .await?;
            }
            "workflow" => {
                let w = m["workflows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|w| parts::workflow(name, w["id"].as_str().unwrap(), self.team) == key)
                    .ok_or_else(missing)?;
                if self
                    .tx
                    .query_opt("SELECT 1 FROM workflows WHERE id=$1", &[&key])
                    .await?
                    .is_none()
                {
                    return Err(missing());
                }
                self.workflow(&m, w, key, true, paused).await?;
            }
            _ => return Err(missing()),
        }
        self.tx.execute("UPDATE plugin_contributions SET detached_at=NULL,detached_by=NULL WHERE plugin_id=$1 AND kind=$2 AND entity_id=$3",&[&self.id,&kind,&key]).await?;
        Ok(())
    }
    async fn set_state(&mut self, state: &str) -> Result<(), Error> {
        self.tx.execute("UPDATE plugins SET state=$2,updated_at=$3,disabled_at=CASE WHEN $2='disabled' THEN $3 WHEN $2='removed' THEN disabled_at END,removed_at=CASE WHEN $2='removed' THEN $3 END WHERE id=$1",&[&self.id,&state,&self.now]).await?;
        for row in self.tx.query("SELECT kind,entity_id FROM plugin_contributions WHERE plugin_id=$1 ORDER BY kind='document',kind,seq",&[&self.id]).await?{
            self.live(row.try_get(0)?,row.try_get(1)?,state=="enabled",false).await?;
        }
        Ok(())
    }
}
pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    v: &Value,
    fetched: Option<&Fetched>,
) -> Result<Option<Saved>, Error> {
    let source = &v["source"];
    let team = source["scope"]["teamId"].as_str().unwrap_or_default();
    let id = if let Some(s) = fetched {
        format!("{}@{team}", s.manifest["name"].as_str().unwrap())
    } else {
        v["id"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("edit_plugin: missing validated plugin id"))?
            .to_owned()
    };
    tx.query_one("SELECT pg_advisory_xact_lock(105902,hashtext($1))", &[&id])
        .await?;
    let row = tx
        .query_opt(
            "SELECT state,scope_team_id FROM plugins WHERE id=$1 FOR UPDATE",
            &[&id],
        )
        .await?;
    let at = SystemTime::now();
    let mut edit = Edit {
        tx,
        actor,
        id: &id,
        team,
        now: crate::timestamp(at),
        at,
        events: vec![],
    };
    let mut before = None;
    if let Some(s) = fetched {
        edit.record(s, source).await?;
        match alone(tx, edit.install(s)).await? {
            Ok(()) => {}
            Err(Error::Unavailable) => return Ok(None),
            Err(refused) => return Err(refused),
        }
    } else {
        let old=row.as_ref().ok_or_else(||problem(json!({"code":"unknown_plugin","message":format!("Plugin \"{id}\" not found."),"path":"id"})))?;
        edit.team = old.try_get(1)?;
        let state = old.try_get::<_, &str>(0)?;
        if let Some(next) = v["state"].as_str() {
            edit.set_state(next).await?;
        } else if state == "removed" {
            return Err(problem(
                json!({"code":"plugin_removed","message":format!("Plugin \"{id}\" was removed."),"path":"id"}),
            ));
        } else if let Some(key) = v["restore"]["contribution"].as_str() {
            edit.restore(key, state != "enabled").await?;
        } else {
            before = Some(edit.view().await?);
            edit.set_state("removed").await?;
        }
    }
    let view = match before {
        Some(p) => p,
        None => edit.view().await?,
    };
    Ok(Some(Saved {
        view,
        events: edit.events,
    }))
}
