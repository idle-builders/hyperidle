use crate::changes::{Effects, Error, alone, problem, record_change};
use hyperidle_pg::Transaction;
use serde_json::{Value, json};
use std::time::SystemTime;

mod parents;

/// Who makes the edits that follow from somebody else's.
const SYSTEM: &str = "system:propagation";

/// The stored dependency ids, in their order. Anything but a JSON array of them has none.
fn dependency_ids(stored: Option<&str>) -> Vec<String> {
    stored
        .and_then(|stored| serde_json::from_str::<Vec<Value>>(stored).ok())
        .into_iter()
        .flatten()
        .filter_map(|id| match id {
            Value::String(id) => Some(id),
            _ => None,
        })
        .collect()
}

fn issue(code: &str, message: impl AsRef<str>, path: &str) -> Value {
    json!({"code":code,"message":message.as_ref(),"path":path})
}
fn field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v[key].as_str().filter(|s| !s.is_empty())
}

struct Graph<'a> {
    tx: &'a Transaction<'a>,
    actor: &'a str,
    now: &'a str,
    events: Vec<crate::changes::Event>,
    nudges: Vec<String>,
}
pub async fn lock_graph(tx: &Transaction<'_>) -> Result<(), Error> {
    // Parent and dependency checks span multiple rows. Serialize graph edits within this workspace.
    tx.query_one(
        "SELECT pg_advisory_xact_lock(106513,hashtext(current_schema()))",
        &[],
    )
    .await?;
    Ok(())
}

/// The edit a card, its withdrawal or a verdict makes to its task, as the system
/// and as a step of its own. Returns the task when that moved it to done or stopped.
pub async fn from_message(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    now: &str,
    events: &mut Vec<crate::changes::Event>,
    nudges: &mut Vec<String>,
) -> Result<Option<String>, Error> {
    lock_graph(tx).await?;
    let mut graph = Graph {
        tx,
        actor,
        now,
        events: vec![],
        nudges: vec![],
    };
    let Some((id, finished, _)) = follows(tx, Box::pin(graph.edit(input, true))).await? else {
        return Ok(None);
    };
    events.append(&mut graph.events);
    nudges.append(&mut graph.nudges);
    Ok(finished.then_some(id))
}

pub async fn finish_parents(
    tx: &Transaction<'_>,
    id: &str,
    now: &str,
    events: &mut Vec<crate::changes::Event>,
    nudges: &mut Vec<String>,
) -> Result<(), Error> {
    let mut graph = Graph {
        tx,
        actor: SYSTEM,
        now,
        events: vec![],
        nudges: vec![],
    };
    graph.finish_parents(id).await?;
    events.append(&mut graph.events);
    nudges.append(&mut graph.nudges);
    Ok(())
}

/// Runs a step that follows from a change already made. One that fails is logged
/// and takes nothing back.
async fn follows<T>(
    tx: &Transaction<'_>,
    step: impl Future<Output = Result<T, Error>>,
) -> Result<Option<T>, Error> {
    Ok(match alone(tx, step).await? {
        Ok(value) => Some(value),
        Err(e) => {
            // An unavailable database has logged its cause already.
            if let Error::Problems(problems) = e {
                hyperidle_domain::log::warn(
                    "task.follow",
                    "refused",
                    json!({"problems": problems}),
                );
            }
            None
        }
    })
}

impl Graph<'_> {
    async fn waits(&self, ids: &[String]) -> Result<bool, Error> {
        if ids.is_empty() {
            return Ok(false);
        }
        Ok(self.tx.query_opt("SELECT 1 FROM unnest($1::text[]) dep LEFT JOIN tasks t ON t.id=dep WHERE t.state IS DISTINCT FROM 'done' LIMIT 1",&[&ids]).await?.is_some())
    }
    async fn validate(
        &self,
        input: &Value,
        prev: &Value,
        next: &Value,
        waiting: bool,
        internal: bool,
    ) -> Result<(), Error> {
        let editing = !prev.is_null();
        let mut issues = crate::task_rules::problems(next, editing.then_some(prev));
        if next["state"] == "review" && prev["state"] != "review" && !internal {
            issues.push(issue(
                "state_review_requires_card",
                "Reviewing a task requires sending a review card first.",
                "state",
            ));
        }
        let id = prev["id"].as_str();
        if let (Some(parent), Some(id)) = (input["parentTaskId"].as_str(), id) {
            if id==parent{issues.push(issue("cycle","A task cannot be its own parent.","parentTaskId"))}
    else if self.tx.query_opt("WITH RECURSIVE chain AS (SELECT id,parent_task_id FROM tasks WHERE id=$1 UNION SELECT t.id,t.parent_task_id FROM tasks t JOIN chain c ON c.parent_task_id=t.id) SELECT 1 FROM chain WHERE id=$2",&[&parent,&id]).await?.is_some(){
      issues.push(issue("cycle","That would make the task its own ancestor.","parentTaskId"))
    }
        }
        if let Some(deps) = input["dependencies"].as_array() {
            for dep in deps.iter().filter_map(Value::as_str) {
                if Some(dep) == id {
                    issues.push(issue(
                        "cycle",
                        "A task cannot depend on itself.",
                        "dependencies",
                    ));
                    continue;
                }
                let row=self.tx.query_opt("WITH RECURSIVE deps(id) AS (
      SELECT id FROM tasks WHERE id=$1
      UNION SELECT d.value FROM deps JOIN tasks t ON deps.id=t.id
      CROSS JOIN LATERAL jsonb_array_elements(CASE WHEN pg_input_is_valid(t.dependencies,'jsonb') THEN CASE WHEN jsonb_typeof(t.dependencies::jsonb)='array' THEN t.dependencies::jsonb END END) item
      CROSS JOIN LATERAL (SELECT item #>> '{}' AS value) d WHERE jsonb_typeof(item)='string')
      SELECT state,EXISTS(SELECT 1 FROM deps WHERE id=$2) FROM tasks WHERE id=$1",&[&dep,&id]).await?;
                let Some(row) = row else {
                    issues.push(issue(
                        "dependency_not_found",
                        format!("Dependency '{dep}' not found"),
                        "dependencies",
                    ));
                    continue;
                };
                if row.try_get::<_, &str>(0)? == "killed" {
                    issues.push(issue(
                        "dependency_killed",
                        format!("Dependency '{dep}' was killed and can never finish."),
                        "dependencies",
                    ))
                }
                if row.try_get::<_, bool>(1)? {
                    issues.push(issue(
                        "cycle",
                        format!("Dependency '{dep}' already depends on this task, transitively."),
                        "dependencies",
                    ))
                }
            }
        }
        if editing
            && prev["state"] != next["state"]
            && waiting
            && (next["state"] == "accepted"
                || (next["state"] == "in_progress" && prev["state"] != "blocked"))
        {
            issues.push(issue(
                "dependency_blocked",
                "This task is waiting on a dependency that has not finished.",
                "state",
            ))
        }
        if let Some(owner) = input["ownerAgentId"]
            .as_str()
            .filter(|_| input["ownerAgentId"] != prev["ownerAgentId"])
        {
            match self
                .tx
                .query_opt("SELECT kind FROM users WHERE id=$1", &[&owner])
                .await?
            {
                None => issues.push(issue(
                    "owner_not_found",
                    "Owner does not exist.",
                    "ownerAgentId",
                )),
                Some(row) if row.try_get::<_, &str>(0)? != "ai" => issues.push(issue(
                    "owner_not_agent",
                    "Only an agent or run can own a task. A person cannot be assigned a task.",
                    "ownerAgentId",
                )),
                _ => {}
            }
        }
        if issues.is_empty() {
            Ok(())
        } else {
            Err(Error::Problems(issues))
        }
    }
    async fn tell(
        &mut self,
        agent: &str,
        task: &str,
        key: &str,
        stop: bool,
        change: Option<&str>,
    ) -> Result<(), Error> {
        let reason = if stop { "task_stop" } else { "task_run" };
        if self.tx.query_opt("INSERT INTO inbox(id,user_id,reason,key,object_id,change_id,created_at)
 SELECT gen_random_uuid()::text,id,$2,$3,$4,$5,$6 FROM users WHERE id=$1 AND kind='ai' AND ($7 OR (role<>'system' AND status IN ('active','idle'))) ON CONFLICT(user_id,key) DO NOTHING RETURNING id",
 &[&agent,&reason,&key,&task,&change,&self.now,&stop]).await?.is_some(){
 self.nudges.push(agent.into());
 }
        Ok(())
    }
    async fn attempt(
        &mut self,
        id: &str,
        agent: &str,
        occasion: &str,
    ) -> Result<Option<String>, Error> {
        let row=self.tx.query_opt("INSERT INTO task_dispatch_attempts(id,task_id,occasion,agent_id,ordinal,status,created_at,updated_at)
 SELECT gen_random_uuid()::text,$1,$2,$3,count(*)+1,'requested',$4,$4 FROM task_dispatch_attempts WHERE task_id=$1 ON CONFLICT DO NOTHING RETURNING id",
 &[&id,&occasion,&agent,&self.now]).await?;
        row.map(|r| Ok(r.try_get(0)?)).transpose()
    }
    async fn dispatch(
        &mut self,
        id: &str,
        agent: &str,
        occasion: &str,
        change: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let Some(attempt) = self.attempt(id, agent, occasion).await? else {
            return Ok(None);
        };
        self.tell(agent, id, &format!("task-run:{attempt}"), false, change)
            .await?;
        Ok(Some(attempt))
    }
    /// An edit that follows from this one, made and refused on its own.
    async fn follow(&mut self, actor: &str, input: Value, now: &str) -> Result<bool, Error> {
        let mut next = Graph {
            tx: self.tx,
            actor,
            now,
            events: vec![],
            nudges: vec![],
        };
        let done = follows(self.tx, Box::pin(next.edit(&input, false))).await?;
        if done.is_some() {
            self.events.append(&mut next.events);
            self.nudges.append(&mut next.nudges);
        }
        Ok(done.is_some())
    }
    /// Frees what waited for a finished task, or drops a stopped one from
    /// everything that waited for it.
    async fn dependents(&mut self, id: &str, killed: bool) -> Result<(), Error> {
        let rows = self
            .tx
            .query(
                "SELECT id,state,dependencies FROM tasks
           WHERE ($2 OR state='hold') AND dependencies IS NOT NULL
           AND CASE WHEN pg_input_is_valid(dependencies,'jsonb') THEN
              jsonb_typeof(dependencies::jsonb)='array' AND dependencies::jsonb ? $1
           ELSE false END ORDER BY position,created_at,id",
                &[&id, &killed],
            )
            .await?;
        // Stopping is part of the request; freeing happens at a moment of its own,
        // one for everything it frees.
        let now = if killed {
            self.now.to_owned()
        } else {
            crate::timestamp(SystemTime::now())
        };
        for r in rows {
            let task: &str = r.try_get(0)?;
            let mut deps = dependency_ids(r.try_get(2)?);
            let patch = if killed {
                deps.retain(|dep| dep != id);
                let mut patch = json!({"id":task,"dependencies":if deps.is_empty(){Value::Null}else{json!(deps)}});
                if r.try_get::<_, &str>(1)? == "hold" {
                    patch["state"] = json!("proposed");
                }
                patch
            } else {
                if self.waits(&deps).await? {
                    continue;
                }
                json!({"id":task,"state":"accepted"})
            };
            self.follow(SYSTEM, patch, &now).await?;
        }
        Ok(())
    }
    /// Starts the parts that stopped waiting while they were held or stopped.
    async fn release(&mut self, id: &str) -> Result<(), Error> {
        let rows = self
            .tx
            .query(
                "WITH RECURSIVE parts AS (
                   SELECT id,0 depth,ARRAY[id] visited FROM tasks WHERE id=$1
                   UNION ALL
                   SELECT t.id,p.depth+1,p.visited||t.id FROM parts p JOIN tasks t ON t.parent_task_id=p.id
                   WHERE p.depth<32 AND NOT (t.id=ANY(p.visited))
                 )
                 SELECT id,dependencies FROM tasks WHERE state='hold' AND id IN (SELECT id FROM parts)
                 ORDER BY position,created_at,id",
                &[&id],
            )
            .await?;
        for r in rows {
            let deps = dependency_ids(r.try_get(1)?);
            if !deps.is_empty() && !self.waits(&deps).await? {
                let input = json!({"id":r.try_get::<_,&str>(0)?,"state":"accepted"});
                self.follow(self.actor, input, self.now).await?;
            }
        }
        Ok(())
    }
    /// Stops or pauses the parts with their task. Returns everything this
    /// stopped, deepest first and the task itself last.
    async fn cascade(&mut self, prev: &Value, next: &Value) -> Result<Vec<String>, Error> {
        let id = next["id"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("task cascade: missing id"))?;
        let kill = next["state"] == "killed" && prev["state"] != "killed";
        let pause = !prev.is_null() && prev["paused"] != next["paused"];
        let mut killed = vec![];
        if !kill && !pause {
            return Ok(killed);
        }
        // A part with an unanswered question or an undecided review waits for that,
        // even one that was deleted or that the person resuming cannot read.
        let rows=self.tx.query("WITH RECURSIVE parts AS (
 SELECT id,0 depth,ARRAY[id] visited FROM tasks WHERE id=$1
 UNION ALL
 SELECT t.id,p.depth+1,p.visited||t.id FROM parts p JOIN tasks t ON t.parent_task_id=p.id
 WHERE p.depth<32 AND NOT (t.id=ANY(p.visited)))
 SELECT t.id,state,paused,owner_agent_id,NOT EXISTS(SELECT 1 FROM tasks c WHERE c.parent_task_id=t.id),
 EXISTS(SELECT 1 FROM messages m WHERE m.thread_id=t.thread_id AND m.type IN ('review','questionnaire') AND m.resolved_at IS NULL)
 FROM parts p JOIN tasks t ON t.id=p.id ORDER BY CASE WHEN $2 THEN depth END DESC,position,created_at,t.id FOR UPDATE OF t",&[&id,&kill]).await?;
        for r in rows {
            let part: &str = r.try_get(0)?;
            let state: &str = r.try_get(1)?;
            let old: Option<&str> = r.try_get(2)?;
            let owner: Option<&str> = r.try_get(3)?;
            let closed = matches!(state, "done" | "killed");
            let paused = next["paused"].as_str();
            if kill && (part == id || !closed) {
                killed.push(part.to_owned());
                if part != id {
                    self.tx
                        .execute(
                            "UPDATE tasks SET state='killed',updated_at=$2 WHERE id=$1",
                            &[&part, &self.now],
                        )
                        .await?;
                    self.events.push(
                        record_change(
                            "task",
                            self.tx,
                            self.actor,
                            self.now,
                            "changed",
                            Some(json!({"id":part,"state":state})),
                            json!({"id":part,"state":"killed"}),
                        )
                        .await?,
                    );
                }
                if let Some(agent) = owner {
                    self.tell(agent, part, &format!("task-stop:{part}:killed"), true, None)
                        .await?
                }
            }
            if !pause {
                continue;
            }
            if part != id && old != paused && (paused.is_none() || (!closed && !kill)) {
                self.tx
                    .execute(
                        "UPDATE tasks SET paused=$2,updated_at=$3 WHERE id=$1",
                        &[&part, &paused, &self.now],
                    )
                    .await?;
                self.events.push(
                    record_change(
                        "task",
                        self.tx,
                        self.actor,
                        self.now,
                        "changed",
                        Some(json!({"id":part,"paused":old})),
                        json!({"id":part,"paused":paused}),
                    )
                    .await?,
                );
            }
            let Some(agent) = owner.filter(|_| !kill) else {
                continue;
            };
            if paused == Some("stopped") {
                self.tell(
                    agent,
                    part,
                    &format!("task-stop:{part}:stopped:{}", self.now),
                    true,
                    None,
                )
                .await?;
            } else if paused.is_none()
                && prev["paused"] == "stopped"
                && matches!(state, "accepted" | "in_progress")
                && r.try_get::<_, bool>(4)?
                && !r.try_get::<_, bool>(5)?
            {
                self.dispatch(part, agent, "restart", None).await?;
            }
        }
        Ok(killed)
    }

    async fn thread(&mut self, prev: &Value, input: &Value, next: &Value) -> Result<String, Error> {
        let owner = field(next, "ownerAgentId");
        let existing = field(prev, "threadId").or_else(|| field(input, "threadId"));
        let request = if let Some(id) = existing {
            if !prev.is_null() && input["startRun"] != true {
                return Ok(id.into());
            }
            let missing =
                || problem(json!({"code":"not_found","message":format!("Thread {id} not found")}));
            let r=self.tx.query_opt("SELECT participants FROM threads WHERE id=$1 AND deleted_at IS NULL FOR UPDATE",&[&id]).await?.ok_or_else(missing)?;
            if crate::visibility::threads(self.tx, self.actor, &[id.to_owned()])
                .await?
                .is_empty()
            {
                return Err(missing());
            }
            let members = crate::conversations::participants(r.try_get(0)?);
            let Some(agent) = owner.filter(|a| !members.iter().any(|m| m == a)) else {
                return Ok(id.into());
            };
            let members: Vec<_> = members.iter().map(String::as_str).chain([agent]).collect();
            json!({"id":id,"members":members})
        } else {
            json!({"host":{"kind":"team","id":next["teamId"]},"members":owner.into_iter().collect::<Vec<_>>()})
        };
        let (id, events) = crate::adjust::write(self.tx, self.actor, &request, self.now).await?;
        self.events.extend(events);
        Ok(id)
    }
    async fn persist(
        &mut self,
        input: &Value,
        prev: &Value,
        next: &mut Value,
    ) -> Result<crate::changes::Event, Error> {
        let create = prev.is_null();
        let id = next["id"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("task persist: missing id"))?
            .to_owned();
        let team = next["teamId"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("task persist: missing teamId"))?
            .to_owned();
        let parent = next["parentTaskId"].as_str().map(str::to_owned);
        if create {
            next["startedBy"] = json!(self.actor);
            next["createdAt"] = json!(self.now);
            // A new task takes neither from the request.
            next["archivedAt"] = Value::Null;
            next["tokensActualJson"] = Value::Null;
            if next["position"].as_f64() == Some(0.0) {
                next["position"]=json!(self.tx.query_one("SELECT COALESCE(MAX(position),-1)::bigint+1 FROM tasks WHERE parent_task_id IS NOT DISTINCT FROM $1 AND team_id=$2",&[&parent,&team]).await?.try_get::<_,i64>(0)?)
            }
        } else if let Some(out) = input.get("outcome") {
            next["outcomeVerdict"] = out["verdict"].clone();
            next["outcomeSummary"] = out["summary"].clone();
            next["outcomeRecordedAt"] = json!(self.now);
            next["outcomeRecordedBy"] = json!(self.actor);
        }
        next["updatedAt"] = json!(self.now);
        if next["state"] != "review" {
            next["reviewMessageId"] = Value::Null
        }
        let note = field(input, "appendNote")
            .filter(|_| !create)
            .map(|s| format!("[{} {}] {s}", self.now, self.actor));
        let position = next["position"]
            .as_i64()
            .and_then(|n| i32::try_from(n).ok())
            .ok_or_else(|| crate::changes::unavailable("task persist: invalid position"))?;
        let criteria = next["doneWhen"].to_string();
        let reasons = next["reasons"].to_string();
        let args: &[&(dyn hyperidle_pg::types::ToSql + Sync)] = &[
            &id,
            &parent,
            &team,
            &next["ownerAgentId"].as_str(),
            &next["title"].as_str(),
            &next["description"].as_str(),
            &next["descriptionFormat"].as_str(),
            &criteria,
            &next["state"].as_str(),
            &next["dependencies"].as_str(),
            &position,
            &reasons,
            &next["sourceDocumentId"].as_str(),
            &next["paused"].as_str(),
            &next["workflowId"].as_str(),
            &next["workflowStepId"].as_str(),
            &self.now,
            &next["threadId"].as_str(),
            &next["startedBy"].as_str(),
            &next["reviewMessageId"].as_str(),
            &next["archivedAt"].as_str(),
            &next["tokensActualJson"].as_str(),
            &next["outcomeVerdict"].as_str(),
            &next["outcomeSummary"].as_str(),
            &next["outcomeRecordedAt"].as_str(),
            &next["outcomeRecordedBy"].as_str(),
            &note,
        ];
        if create {
            self.tx.execute("INSERT INTO tasks(id,parent_task_id,team_id,owner_agent_id,title,description,description_format,done_when,state,dependencies,position,reasons,source_document_id,paused,workflow_id,workflow_step_id,updated_at,created_at,thread_id,started_by,review_message_id,archived_at,tokens_actual_json)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$17,$18,$19,$20,$21,$22)",&args[..22]).await?;
        } else {
            self.tx.execute(r#"UPDATE tasks SET parent_task_id=$2,team_id=$3,owner_agent_id=$4,title=$5,description=$6,description_format=$7,done_when=$8,state=$9,dependencies=$10,position=$11,reasons=$12,source_document_id=$13,paused=$14,workflow_id=$15,workflow_step_id=$16,updated_at=$17,thread_id=$18,started_by=$19,review_message_id=$20,archived_at=$21,tokens_actual_json=$22,outcome_verdict=$23,outcome_summary=$24,outcome_recorded_at=$25,outcome_recorded_by=$26,notes=CASE WHEN $27::text IS NULL THEN notes WHEN COALESCE(notes,'')='' THEN $27 ELSE notes || E'\n\n---\n\n' || $27 END WHERE id=$1"#,args).await?;
        }
        let mut before = json!({"id":id});
        let mut after = before.clone();
        for (k, v) in next
            .as_object()
            .ok_or_else(|| crate::changes::unavailable("task persist: next is not an object"))?
        {
            if matches!(k.as_str(), "id" | "need" | "notes" | "completedAt")
                || (!create && v == &prev[k])
                // A new task has none of these yet.
                || (create
                    && (k.starts_with("outcome")
                        || matches!(
                            k.as_str(),
                            "reviewMessageId" | "archivedAt" | "tokensActualJson"
                        )))
            {
                continue;
            }
            let stored = |v: &Value| {
                if matches!(k.as_str(), "doneWhen" | "reasons") {
                    json!(v.to_string())
                } else {
                    v.clone()
                }
            };
            if !create {
                before[k] = stored(&prev[k])
            }
            after[k] = stored(v);
        }
        if let Some(note) = note {
            after["appendNote"] = json!(note)
        }
        record_change(
            "task",
            self.tx,
            self.actor,
            self.now,
            if create { "created" } else { "changed" },
            (!create).then_some(before),
            after,
        )
        .await
    }

    /// Makes one edit and what it causes. Returns the task, whether the edit
    /// moved it to done or stopped, and its thread.
    async fn edit(
        &mut self,
        input: &Value,
        internal: bool,
    ) -> Result<(String, bool, String), Error> {
        if !internal
            && ["workflowId", "workflowStepId", "reviewMessageId"]
                .iter()
                .any(|k| input.get(k).is_some())
        {
            return Err(problem(issue(
                "forbidden",
                "Only the system sets a task's workflow and the card it waits on.",
                "workflowId",
            )));
        }
        let mut input = input.clone();
        let prev = if let Some(id) = field(&input, "id") {
            let missing =
                || problem(json!({"code":"not_found","message":format!("Task {id} not found")}));
            self.tx
                .query_opt("SELECT id FROM tasks WHERE id=$1 FOR UPDATE", &[&id])
                .await?
                .ok_or_else(missing)?;
            crate::task_rows::rows(self.tx.client(), &json!({"ids":[id]}))
                .await?
                .pop()
                .ok_or_else(missing)?
        } else {
            // A new task takes an empty id as it is given.
            if input.get("id").is_none() {
                input["id"] = json!(
                    self.tx
                        .query_one("SELECT gen_random_uuid()::text", &[])
                        .await?
                        .try_get::<_, String>(0)?
                );
            }
            Value::Null
        };
        let create = prev.is_null();
        let id = input["id"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("task write: missing id"))?
            .to_owned();
        if create && let Some(parent) = field(&input, "parentTaskId") {
            let row = self
                .tx
                .query_opt("SELECT team_id,paused FROM tasks WHERE id=$1", &[&parent])
                .await?
                .ok_or_else(|| {
                    problem(issue(
                        "parent_not_found",
                        "Parent task not found",
                        "parentTaskId",
                    ))
                })?;
            if input.get("teamId").is_none() {
                input["teamId"] = json!(row.try_get::<_, &str>(0)?)
            }
            if input.get("paused").is_none() {
                input["paused"] = json!(row.try_get::<_, Option<&str>>(1)?)
            }
        }
        if let Some(src) = input["sourceDocumentId"].as_str() {
            let sql = format!(
                "SELECT 1 FROM documents d WHERE d.id=$2 AND {} FOR SHARE",
                crate::document_rows::VISIBLE
            );
            if self
                .tx
                .query_opt(&sql, &[&self.actor, &src])
                .await?
                .is_none()
            {
                return Err(problem(issue(
                    "source_document_not_found",
                    format!("Document '{src}' not found"),
                    "sourceDocumentId",
                )));
            }
        }
        if !create && input.get("version").is_some() && input["version"] != prev["updatedAt"] {
            return Err(problem(
                json!({"code":"stale","message":"The task changed since you last read it."}),
            ));
        }
        let old = prev["state"].as_str();
        let mut state = input["state"].as_str().or(old).unwrap_or("proposed");
        let deps = match input.get("dependencies") {
            Some(v) => v
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|d| d.as_str().map(str::to_owned))
                .collect(),
            None => dependency_ids(prev["dependencies"].as_str()),
        };
        let waiting = self.waits(&deps).await?;
        if waiting
            && (create
                || (Some(state) == old
                    && input["dependencies"].is_array()
                    && matches!(state, "accepted" | "proposed")))
        {
            state = "hold"
        }
        let run = input["startRun"] == true;
        if run && input.get("ownerAgentId").is_some() {
            return Err(problem(issue(
                "start_run_exclusive",
                "startRun and ownerAgentId cannot both be set.",
                "startRun",
            )));
        }
        let mut next =
            crate::task_input::candidate((!create).then_some(&prev), &input, state, self.now);
        if run && field(&next, "teamId").is_none() {
            return Err(problem(issue(
                "team_id_required",
                "startRun requires a team.",
                "startRun",
            )));
        }
        self.validate(&input, &prev, &next, waiting, internal)
            .await?;
        if run {
            if let Some(r) = self
                .tx
                .query_opt(
                    "SELECT name FROM users WHERE id=$1 AND run AND status<>'retired'",
                    &[&prev["ownerAgentId"].as_str()],
                )
                .await?
            {
                return Err(problem(issue(
                    "run_already_owns",
                    format!(
                        "{} is already working on this task.",
                        r.try_get::<_, &str>(0)?
                    ),
                    "startRun",
                )));
            }
            let agent = crate::program_run::create(
                self.tx,
                self.actor,
                field(&next, "teamId"),
                input["program"].as_str().unwrap_or("claude"),
                input["discipline"].as_str(),
                field(&next, "sourceDocumentId"),
                self.now,
            )
            .await?;
            self.events.push(crate::changes::Event::agent(&agent));
            next["ownerAgentId"] = json!(agent);
        }
        let thread = self.thread(&prev, &input, &next).await?;
        next["threadId"] = json!(thread);
        let event = self.persist(&input, &prev, &mut next).await?;
        let change = event.change.clone();
        self.events.push(event);
        let killed = self.cascade(&prev, &next).await?;
        let active = matches!(old, Some("accepted" | "in_progress"));
        let handoff = active
            && (run || field(&input, "ownerAgentId").is_some())
            && next["ownerAgentId"] != prev["ownerAgentId"];
        let mut wake = None;
        if let Some(agent) = field(&next, "ownerAgentId")
            && (handoff || (!active && state == "accepted"))
        {
            let occasion = if handoff {
                "owner_handoff"
            } else if old == Some("hold") {
                "retry"
            } else {
                "accepted"
            };
            if let Some(attempt) = self.attempt(&id, agent, occasion).await? {
                wake = Some((agent.to_owned(), attempt));
            }
        }
        if let Some(agent) = field(&prev, "ownerAgentId")
            && (next["ownerAgentId"] != prev["ownerAgentId"]
                || (state == "done" && old != Some("done")))
        {
            let retired = self
                .tx
                .execute(
                    "UPDATE users SET status='retired' WHERE id=$1 AND run",
                    &[&agent],
                )
                .await?;
            if retired > 0 || (handoff && wake.is_some()) {
                let suffix = wake.as_ref().map_or(self.now, |(_, a)| a.as_str());
                self.tell(agent, &id, &format!("task-stop:{id}:{suffix}"), true, None)
                    .await?;
            }
        }
        if let Some((agent, attempt)) = wake {
            self.tell(
                &agent,
                &id,
                &format!("task-run:{attempt}"),
                false,
                Some(&change),
            )
            .await?;
        }
        if !create && next["paused"].is_null() && !prev["paused"].is_null() {
            self.release(&id).await?;
        }
        if !killed.is_empty() {
            // One look for all of them: most stopped tasks have nothing waiting. The rest
            // are dropped one by one, so a task waiting on two of them keeps both.
            let waited: std::collections::HashSet<String> = self
                .tx
                .query(
                    "SELECT DISTINCT dep FROM tasks,jsonb_array_elements_text(CASE
                       WHEN NOT pg_input_is_valid(dependencies,'jsonb') THEN '[]'
                       WHEN jsonb_typeof(dependencies::jsonb)='array' THEN dependencies::jsonb
                       ELSE '[]' END) dep WHERE dep=ANY($1)",
                    &[&killed],
                )
                .await?
                .into_iter()
                .map(|r| r.try_get(0))
                .collect::<Result<_, _>>()?;
            for part in killed {
                if waited.contains(&part) {
                    self.dependents(&part, true).await?;
                }
            }
        }
        let finished = !create && state != old.unwrap_or_default();
        if finished && state == "done" {
            self.dependents(&id, false).await?;
        }
        Ok((id, finished && matches!(state, "done" | "killed"), thread))
    }
}

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    now: &str,
) -> Result<(Value, Effects), Error> {
    let (mut graph, id, finished, _) = stage(tx, actor, input, now, false).await?;
    let view = crate::task_view::open(tx.client(), actor, &id)
        .await?
        .ok_or_else(|| crate::changes::unavailable("edit_task: saved task missing from view"))?;
    // The old server answered first and finished the parents after.
    if finished {
        graph.finish_parents(&id).await?;
    }
    let effects = Effects {
        events: graph.events,
        nudges: graph.nudges,
    };
    Ok((view, effects))
}
/// A workflow's new task, which finishes nothing above it. Returns only the task's thread.
pub async fn launch(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    now: &str,
) -> Result<(String, Effects), Error> {
    let (graph, _, _, thread) = stage(tx, actor, input, now, true).await?;
    let effects = Effects {
        events: graph.events,
        nudges: graph.nudges,
    };
    Ok((thread, effects))
}
async fn stage<'a>(
    tx: &'a Transaction<'a>,
    actor: &'a str,
    input: &Value,
    now: &'a str,
    internal: bool,
) -> Result<(Graph<'a>, String, bool, String), Error> {
    lock_graph(tx).await?;
    let mut graph = Graph {
        tx,
        actor,
        now,
        events: vec![],
        nudges: vec![],
    };
    let (id, finished, thread) = graph.edit(input, internal).await?;
    Ok((graph, id, finished, thread))
}

#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/support/mod.rs"]
mod support;

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn dispatch_attempts_follow_the_previous_state_and_share_the_edit_transaction() {
    support::migrated(async |url, db| {
        let (mut client, conn) = url
            .parse::<hyperidle_pg::Config>()
            .unwrap()
            .dbname(db)
            .connect()
            .await
            .unwrap();
        tokio::spawn(conn);
        client.batch_execute(
            "INSERT INTO teams(id,name,created_at) VALUES ('t','Team','2025');
             INSERT INTO users(id,name,kind,role,status,created_at)
                 SELECT id,id,'ai','agent','active','2025' FROM unnest(array['a','b','run-id']) id;
             INSERT INTO user_teams(user_id,team_id) SELECT id,'t' FROM users;
             INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,created_at,last_active_at)
                 VALUES ('th','team','t','a','[]','2025','2025');
             INSERT INTO tasks(id,team_id,title,state,owner_agent_id,thread_id,created_at,updated_at)
                 SELECT id,'t',id,'proposed','a','th','2025','2025' FROM unnest(array['first','second']) id;"
        ).await.unwrap();
        let tx = client.transaction().await.unwrap();
        for (id, steps) in [
            (
                "first",
                vec![
                    json!({"state":"accepted"}),
                    json!({"ownerAgentId":"a"}),
                    json!({"ownerAgentId":"b"}),
                    json!({"state":"review","ownerAgentId":"run-id"}),
                ],
            ),
            (
                "second",
                vec![
                    json!({"state":"accepted"}),
                    json!({"state":"in_progress"}),
                    json!({"state":"review","ownerAgentId":"run-id"}),
                ],
            ),
        ] {
            for mut step in steps {
                step["id"] = json!(id);
                assert!(
                    stage(&tx, "a", &step, "2026-01-01T00:00:00.000Z", true)
                        .await
                        .is_ok(),
                    "{step}"
                );
            }
        }
        let rows=tx.query("SELECT task_id,ordinal,occasion,agent_id FROM task_dispatch_attempts ORDER BY task_id,ordinal",&[]).await.unwrap();
        let attempts: Vec<(&str, i32, &str, &str)> = rows
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect();
        assert_eq!(
            attempts,
            [
                ("first", 1, "accepted", "a"),
                ("first", 2, "owner_handoff", "b"),
                ("first", 3, "owner_handoff", "run-id"),
                ("second", 1, "accepted", "a"),
                ("second", 2, "owner_handoff", "run-id")
            ]
        );
        tx.rollback().await.unwrap();
        assert!(
            client
                .query("SELECT id FROM task_dispatch_attempts", &[])
                .await
                .unwrap()
                .is_empty()
        );
    });
}

#[test]
fn only_the_ids_of_a_stored_array_are_dependencies() {
    assert_eq!(
        dependency_ids(Some(r#"["b",5,null,["x"],{},"a","b"]"#)),
        ["b", "a", "b"]
    );
    for stored in [None, Some(""), Some("{}"), Some(r#""a""#), Some("[1,]")] {
        assert!(dependency_ids(stored).is_empty());
    }
}
