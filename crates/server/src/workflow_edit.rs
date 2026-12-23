use crate::changes::{Error, problem};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio_postgres::Transaction;
const SYSTEM: &str = "system:propagation";
fn fail(code: &str, message: impl AsRef<str>, path: &str) -> Error {
    problem(json!({"code":code,"message":message.as_ref(),"path":path}))
}
async fn key(tx: &Transaction<'_>) -> Result<String, Error> {
    Ok(tx
        .query_one("SELECT gen_random_uuid()::text", &[])
        .await?
        .try_get(0)?)
}
async fn allow(tx: &Transaction<'_>, actor: &str, team: &str, path: &str) -> Result<(), Error> {
    if tx.query_opt("SELECT 1 FROM users WHERE id=$1 AND (NOT EXISTS(SELECT FROM user_teams WHERE user_id=$1) OR EXISTS(SELECT FROM user_teams WHERE user_id=$1 AND team_id=$2))",&[&actor,&team]).await?.is_none(){
 return Err(fail("forbidden","You are not in this team.",path))
 }
    Ok(())
}
#[derive(Default)]
pub struct Effects {
    pub events: Vec<Value>,
    pub nudges: Vec<(String, String)>,
}
impl Effects {
    pub fn publish(self, inbox: &crate::Inbox) {
        for event in self.events {
            match event["object"].as_str() {
                Some("document") => inbox.document(event),
                Some("thread") => inbox.thread(event),
                Some("task") => {
                    inbox.changed("tasks".into());
                    inbox.changed(format!("task:{}", event["objectId"].as_str().unwrap()))
                }
                _ => {}
            }
        }
        for (agent, id) in self.nudges {
            inbox.inserted(agent, id)
        }
    }
}
struct Edit<'a> {
    tx: &'a Transaction<'a>,
    actor: &'a str,
    at: OffsetDateTime,
    now: String,
    effects: Effects,
}
impl Edit<'_> {
    async fn steps(
        &mut self,
        wf: &str,
        team: &str,
        name: &str,
        inputs: &[Value],
    ) -> Result<(), Error> {
        let tx = self.tx;
        let mut ids = Vec::<String>::new();
        for input in inputs {
            let id = match input["id"].as_str() {
                Some(id) => id.to_owned(),
                None => key(tx).await?,
            };
            if ids.contains(&id) {
                return Err(fail(
                    "duplicate_step",
                    "Two steps have the same id.",
                    "steps",
                ));
            }
            ids.push(id)
        }
        for id in &ids {
            if tx.query_opt("SELECT 1 WHERE NOT EXISTS(SELECT FROM workflow_steps WHERE id=$1 AND workflow_id=$2)
 AND (EXISTS(SELECT FROM workflow_steps WHERE id=$1) OR EXISTS(SELECT FROM documents WHERE parent_kind='workflow' AND parent_id=$1 AND slot='prompt'))",&[id,&wf]).await?.is_some(){
 return Err(fail("duplicate_step",format!("Step id '{id}' is already in use."),"steps"))
 }
        }
        for (i, step) in inputs.iter().enumerate() {
            if let Some(p) = crate::step_rules::problem(tx, step, &ids, i).await? {
                return Err(problem(p));
            }
        }
        tx.execute(
            "DELETE FROM workflow_steps WHERE workflow_id=$1 AND NOT(id=ANY($2))",
            &[&wf, &ids],
        )
        .await?;
        for (i, (step, id)) in inputs.iter().zip(ids).enumerate() {
            let schedule = step["schedule"].as_str();
            let next = schedule
                .and_then(|s| crate::cron::next_run(s, self.at).ok())
                .map(crate::timestamp);
            tx.execute("INSERT INTO workflow_steps AS s(id,workflow_id,position,who,event,filter,schedule,next_run_at,created_at,updated_at)
 VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$9)
 ON CONFLICT(id) DO UPDATE SET position=$3,who=$4,event=$5,filter=$6,schedule=$7,
 next_run_at=CASE WHEN s.schedule=$7 AND s.next_run_at IS NOT NULL THEN s.next_run_at ELSE $8 END,updated_at=$9 WHERE s.workflow_id=$2",
 &[&id,&wf,&(i as i32),&step["who"].to_string(),&step["event"].as_str(),&step.get("filter").map(Value::to_string),&schedule,&next,&self.now]).await?;
            let Some(body) = step["prompt"].as_str() else {
                continue;
            };
            let old=tx.query_opt("SELECT id,body FROM documents WHERE parent_kind='workflow' AND parent_id=$1 AND slot='prompt' ORDER BY position,title,id LIMIT 1 FOR UPDATE",&[&id]).await?;
            let request = if let Some(old) = old {
                if old.try_get::<_, &str>(1)? == body {
                    continue;
                }
                json!({"id":old.try_get::<_,&str>(0)?,"body":body})
            } else {
                let title = if inputs.len() == 1 {
                    name.into()
                } else {
                    format!("{name} · step {}", i + 1)
                };
                json!({"title":title,"body":body,"format":"markdown","status":"active","slot":"prompt","parent":{"kind":"workflow","id":id},"scopeKind":"team","scopeId":team})
            };
            let saved =
                crate::document_edit::save(tx, self.actor, &request, &Value::Null, &self.now, true)
                    .await?;
            self.effects.events.extend(saved.events);
        }
        Ok(())
    }
}

pub enum Trigger<'a> {
    Manual(&'a str),
    Schedule,
    Event(&'a str),
}

pub async fn fire(
    tx: &Transaction<'_>,
    step: &str,
    trigger: Trigger<'_>,
    now: &str,
) -> Result<(String, Effects), Error> {
    let r=tx.query_opt("SELECT w.id,w.team_id,w.name,s.who,s.schedule,
 (SELECT count(*) FROM workflow_steps WHERE workflow_id=w.id),
 (SELECT count(*) FROM workflow_steps WHERE workflow_id=w.id AND (position<s.position OR (position=s.position AND id<s.id))),
 d.id,d.body FROM workflow_steps s JOIN workflows w ON w.id=s.workflow_id
 LEFT JOIN LATERAL (SELECT id,body FROM documents WHERE parent_kind='workflow' AND parent_id=s.id AND slot='prompt' ORDER BY position,title,id LIMIT 1) d ON true
 WHERE s.id=$1",&[&step]).await?.ok_or_else(||fail("not_found",format!("No step '{step}'."),"run"))?;
    let wf: String = r.try_get(0)?;
    let team: &str = r.try_get(1)?;
    let name: &str = r.try_get(2)?;
    let why = match trigger {
        Trigger::Manual(actor) => {
            allow(tx, actor, team, "run").await?;
            format!("run by hand by {actor}")
        }
        Trigger::Schedule => format!("schedule {}", r.try_get::<_, &str>(4)?),
        Trigger::Event(why) => why.to_owned(),
    };
    let n = r.try_get::<_, i64>(6)? + 1;
    let len: i64 = r.try_get(5)?;
    let title = if len > 1 {
        format!("{name} · step {n}")
    } else {
        name.into()
    };
    let origin = format!("Workflow \"{name}\", step {n} of {len}. Fired by: {why}");
    let body = r
        .try_get::<_, Option<&str>>(8)?
        .filter(|s| !s.is_empty())
        .map_or_else(|| origin.clone(), |s| format!("{s}\n\n{origin}"));
    let mut args = json!({"title":title,"teamId":team,"description":body,"state":"accepted","workflowId":wf,"workflowStepId":step});
    if let Some(id) = r.try_get::<_, Option<&str>>(7)? {
        args["sourceDocumentId"] = json!(id)
    }
    let who: Value = serde_json::from_str(r.try_get(3)?).unwrap_or_default();
    match who["type"].as_str() {
        Some("agent") if who["agentId"].as_str().is_some_and(|s| !s.is_empty()) => {
            args["ownerAgentId"] = who["agentId"].clone()
        }
        Some("program") if who["program"].as_str().is_some_and(|s| !s.is_empty()) => {
            args["startRun"] = json!(true);
            args["program"] = who["program"].clone()
        }
        Some("person") if who["userId"].as_str().is_some_and(|s| !s.is_empty()) => {}
        _ => {
            return Err(problem(
                json!({"code":"bad_step","message":"The step has no who."}),
            ));
        }
    }
    let written = crate::task_edit::stage(tx, SYSTEM, &args, now, true).await?;
    let mut effects = Effects {
        events: written.saved.events,
        nudges: written.nudges,
    };
    if let Some(person) = who["userId"].as_str().filter(|_| who["type"] == "person") {
        if let Some(user) = tx
            .query_opt("SELECT name FROM users WHERE id=$1", &[&person])
            .await?
        {
            let name: &str = user.try_get(0)?;
            let mention = format!("@{name}");
            let message = json!({"threadId":written.saved.view["task"]["threadId"],"text":format!("{mention} this step is yours."),"refs":[{"kind":"mention","identityId":person,"displayName":name,"sourceText":mention}]});
            match crate::send::write(tx, SYSTEM, &message, &Value::Null, now).await {
                Ok(sent) => {
                    effects.events.extend(sent.changes);
                    effects.nudges.extend(sent.nudges);
                }
                Err(Error::Problems(_)) => {
                    eprintln!("ERROR [workflow.fire] workflow person step: message refused");
                }
                Err(err) => return Err(err),
            }
        } else {
            eprintln!("ERROR [workflow.fire] workflow person step: no thread or person");
        }
    }
    Ok((wf, effects))
}

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    at: OffsetDateTime,
) -> Result<(Vec<Value>, Effects), Error> {
    use crate::workflows::{Search, search};
    tx.query_one(
        "SELECT pg_advisory_xact_lock(104732,hashtext(current_schema()))",
        &[],
    )
    .await?;
    let mut edit = Edit {
        tx,
        actor,
        at,
        now: crate::timestamp(at),
        effects: Effects::default(),
    };
    let mut touched = Vec::new();
    for add in input["add"].as_array().into_iter().flatten() {
        let team = add["teamId"].as_str().unwrap();
        allow(tx, actor, team, "teamId").await?;
        let id = key(tx).await?;
        let name = add["name"].as_str().unwrap();
        tx.execute("INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$5)",&[&id,&team,&name,&add["paused"].as_bool().unwrap_or(false),&edit.now]).await?;
        edit.steps(&id, team, name, add["steps"].as_array().unwrap())
            .await?;
        touched.push(id);
    }
    for op in ["change", "remove"] {
        for item in input[op].as_array().into_iter().flatten() {
            let id = if op == "remove" { item } else { &item["id"] }
                .as_str()
                .unwrap();
            let row = tx
                .query_opt(
                    "SELECT team_id,name FROM workflows WHERE id=$1 FOR UPDATE",
                    &[&id],
                )
                .await?
                .ok_or_else(|| fail("not_found", format!("No workflow '{id}'."), op))?;
            let team = row.try_get(0)?;
            allow(tx, actor, team, op).await?;
            if op == "remove" {
                tx.execute("DELETE FROM workflows WHERE id=$1", &[&id])
                    .await?;
                continue;
            }
            let name = item["name"].as_str().unwrap_or(row.try_get(1)?);
            if let Some(steps) = item["steps"].as_array() {
                edit.steps(id, team, name, steps).await?
            }
            tx.execute(
                "UPDATE workflows SET name=$2,paused=coalesce($3,paused),updated_at=$4 WHERE id=$1",
                &[&id, &name, &item["paused"].as_bool(), &edit.now],
            )
            .await?;
            tx.execute("UPDATE plugin_contributions SET detached_at=$2,detached_by=$3 WHERE kind='workflow' AND entity_id=$1",&[&id,&edit.now,&actor]).await?;
            touched.push(id.to_owned());
        }
    }
    for run in input["run"].as_array().into_iter().flatten() {
        let (wf, effects) =
            fire(tx, run.as_str().unwrap(), Trigger::Manual(actor), &edit.now).await?;
        touched.push(wf);
        edit.effects.events.extend(effects.events);
        edit.effects.nudges.extend(effects.nudges);
    }
    let views = search(
        tx.client(),
        actor,
        Search {
            ids: Some(touched),
            team_ids: None,
            agent_id: None,
        },
    )
    .await?;
    Ok((views, edit.effects))
}
