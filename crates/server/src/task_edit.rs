use crate::changes::{Error, Saved, problem, record_change};
use hyperidle_domain::dependencies::parse_task_dependencies;
use serde_json::{Value, json};
use tokio_postgres::Transaction;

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
    nudges: Vec<(String, String)>,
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

pub async fn completed(
    tx: &Transaction<'_>,
    id: &str,
    now: &str,
    events: &mut Vec<crate::changes::Event>,
    nudges: &mut Vec<(String, String)>,
) -> Result<(), Error> {
    let mut graph = Graph {
        tx,
        actor: "system:propagation",
        now,
        events: vec![],
        nudges: vec![],
    };
    graph.dependents(&[id.to_owned()], false).await?;
    events.extend(graph.events);
    nudges.extend(graph.nudges);
    Ok(())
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
    }else if self.tx.query_opt("SELECT 1 FROM tasks WHERE id=$1",&[&parent]).await?.is_none(){
      issues.push(issue("parent_not_found","Parent task not found","parentTaskId"))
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
        if let Some(row)=self.tx.query_opt("INSERT INTO inbox(id,user_id,reason,key,object_id,change_id,created_at)
 SELECT gen_random_uuid()::text,id,$2,$3,$4,$5,$6 FROM users WHERE id=$1 AND kind='ai' AND ($7 OR (role<>'system' AND status IN ('active','idle'))) ON CONFLICT(user_id,key) DO NOTHING RETURNING id",
 &[&agent,&reason,&key,&task,&change,&self.now,&stop]).await?{
 self.nudges.push((agent.into(),row.try_get(0)?));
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
    async fn dependents(&mut self, ids: &[String], killed: bool) -> Result<(), Error> {
        if ids.is_empty() {
            return Ok(());
        }
        let rows = self
            .tx
            .query(
                "SELECT id,state,dependencies FROM tasks
           WHERE ($2 OR state='hold') AND dependencies IS NOT NULL
           AND CASE WHEN pg_input_is_valid(dependencies,'jsonb') THEN
              jsonb_typeof(dependencies::jsonb)='array' AND dependencies::jsonb ?| $1
           ELSE false END ORDER BY position,created_at,id",
                &[&ids, &killed],
            )
            .await?;
        for r in rows {
            let task: &str = r.try_get(0)?;
            let deps = parse_task_dependencies(r.try_get(2)?).unwrap_or_default();
            if !deps.iter().any(|dep| ids.contains(dep)) {
                continue;
            }
            let patch = if killed {
                let remaining: Vec<_> = deps.into_iter().filter(|dep| !ids.contains(dep)).collect();
                let mut patch = json!({"id":task,"dependencies":if remaining.is_empty(){Value::Null}else{json!(remaining)}});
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
            let mut dep_graph = Graph {
                tx: self.tx,
                actor: "system:propagation",
                now: self.now,
                events: vec![],
                nudges: vec![],
            };
            match Box::pin(dep_graph.edit(&patch, false)).await {
                Ok(_) => {
                    self.events.extend(dep_graph.events);
                    self.nudges.extend(dep_graph.nudges);
                }
                Err(Error::Problems(_)) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    async fn cascade(&mut self, prev: &Value, next: &Value) -> Result<(), Error> {
        let id = next["id"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("task cascade: missing id"))?;
        let kill = next["state"] == "killed" && prev["state"] != "killed";
        let pause = !prev.is_null() && prev["paused"] != next["paused"];
        if !kill && !pause {
            return Ok(());
        }
        let rows=self.tx.query("WITH RECURSIVE parts AS (SELECT id,0 depth FROM tasks WHERE id=$1 UNION ALL SELECT t.id,p.depth+1 FROM parts p JOIN tasks t ON t.parent_task_id=p.id WHERE p.depth<32 AND t.id<>$1)
 SELECT t.id,state,paused,review_message_id,owner_agent_id,thread_id,NOT EXISTS(SELECT 1 FROM tasks c WHERE c.parent_task_id=t.id),dependencies FROM parts p JOIN tasks t ON t.id=p.id ORDER BY depth DESC,t.id FOR UPDATE OF t",&[&id]).await?;
        let mut killed = vec![];
        for r in rows {
            let part: &str = r.try_get(0)?;
            let state: &str = r.try_get(1)?;
            let old: Option<&str> = r.try_get(2)?;
            let owner: Option<&str> = r.try_get(4)?;
            let closed = matches!(state, "done" | "killed");
            let paused = next["paused"].as_str();
            if kill && (part == id || !closed) {
                killed.push(part.to_owned());
                if part != id {
                    self.tx.execute("UPDATE tasks SET state='killed',review_message_id=NULL,updated_at=$2 WHERE id=$1",&[&part,&self.now]).await?;
                    let mut before = json!({"id":part,"state":state});
                    let mut after = json!({"id":part,"state":"killed"});
                    if let Some(card) = r.try_get::<_, Option<&str>>(3)? {
                        before["reviewMessageId"] = json!(card);
                        after["reviewMessageId"] = Value::Null
                    }
                    self.events.push(
                        record_change(
                            "task",
                            self.tx,
                            self.actor,
                            self.now,
                            "changed",
                            Some(before),
                            after,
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
            if kill {
                continue;
            }
            if paused.is_none() && state == "hold" {
                let deps = parse_task_dependencies(r.try_get(7)?).unwrap_or_default();
                if !deps.is_empty() && !self.waits(&deps).await? {
                    self.tx
                        .execute(
                            "UPDATE tasks SET state='accepted',updated_at=$2 WHERE id=$1",
                            &[&part, &self.now],
                        )
                        .await?;
                    let event = record_change(
                        "task",
                        self.tx,
                        self.actor,
                        self.now,
                        "changed",
                        Some(json!({"id":part,"state":"hold"})),
                        json!({"id":part,"state":"accepted"}),
                    )
                    .await?;
                    if let Some(agent) = owner {
                        self.dispatch(part, agent, "retry", event.data["id"].as_str())
                            .await?;
                    }
                    self.events.push(event);
                }
            }
            let Some(agent) = owner else { continue };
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
                && r.try_get::<_, bool>(6)?
                && !crate::conversations::has_active(self.tx, r.try_get(5)?).await?
            {
                self.dispatch(part, agent, "restart", None).await?;
            }
        }
        self.dependents(&killed, true).await?;
        Ok(())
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
        let saved = crate::adjust::write(self.tx, self.actor, &request, self.now, false).await?;
        self.events.extend(saved.events);
        Ok(saved.view["thread"]["id"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("task thread view missing id"))?
            .into())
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
            if next["position"].as_f64() == Some(0.0) {
                next["position"]=json!(self.tx.query_one("SELECT LEAST(COALESCE(MAX(position),-1)::bigint+1,2147483647)::int FROM tasks WHERE parent_task_id IS NOT DISTINCT FROM $1 AND team_id=$2",&[&parent,&team]).await?.try_get::<_,i32>(0)?)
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
        let args: &[&(dyn tokio_postgres::types::ToSql + Sync)] = &[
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

    async fn edit(&mut self, input: &Value, internal: bool) -> Result<String, Error> {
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
        lock_graph(self.tx).await?;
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
            input["id"] = json!(
                self.tx
                    .query_one("SELECT gen_random_uuid()::text", &[])
                    .await?
                    .try_get::<_, String>(0)?
            );
            Value::Null
        };
        let create = prev.is_null();
        let id = input["id"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("task write: missing id"))?
            .to_owned();
        if create && let Some(parent) = input["parentTaskId"].as_str() {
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
            None => parse_task_dependencies(prev["dependencies"].as_str()).unwrap_or_default(),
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
            next["ownerAgentId"] = json!(
                crate::program_run::create(
                    self.tx,
                    self.actor,
                    field(&next, "teamId"),
                    input["program"].as_str().unwrap_or("claude"),
                    input["discipline"].as_str(),
                    field(&next, "sourceDocumentId"),
                    self.now
                )
                .await?
            );
        }
        next["threadId"] = json!(self.thread(&prev, &input, &next).await?);
        let event = self.persist(&input, &prev, &mut next).await?;
        let change = event.data["id"].clone();
        self.events.push(event);
        self.cascade(&prev, &next).await?;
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
                change.as_str(),
            )
            .await?;
        }
        if !create && state == "done" && old != Some("done") {
            self.dependents(&[id.clone()], false).await?;
        }
        Ok(id)
    }
}

pub struct Written {
    pub saved: Saved,
    pub nudges: Vec<(String, String)>,
}
pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    now: &str,
) -> Result<Written, Error> {
    stage(tx, actor, input, now, false).await
}
pub async fn stage(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    now: &str,
    internal: bool,
) -> Result<Written, Error> {
    let mut graph = Graph {
        tx,
        actor,
        now,
        events: vec![],
        nudges: vec![],
    };
    let id = graph.edit(input, internal).await?;
    let view = crate::task_view::open(tx.client(), actor, &id)
        .await?
        .ok_or_else(|| crate::changes::unavailable("edit_task: saved task missing from view"))?;
    Ok(Written {
        saved: Saved {
            view,
            events: graph.events,
        },
        nudges: graph.nudges,
    })
}
