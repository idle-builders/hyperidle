use crate::changes::{Error, alone, problem};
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
    pub events: Vec<crate::changes::Event>,
    pub nudges: Vec<(String, String)>,
}
impl Effects {
    pub fn publish(self, inbox: &crate::Inbox) {
        for event in self.events {
            event.publish(inbox)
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
                    hyperidle_domain::log::error(
                        "core-api.compose",
                        "workflow person step: message refused",
                        Value::Null,
                    );
                }
                Err(err) => return Err(err),
            }
        } else {
            hyperidle_domain::log::error(
                "core-api.compose",
                "workflow person step: no thread or person",
                Value::Null,
            );
        }
    }
    Ok((wf, effects))
}

/// One thing a call asks for.
enum Item<'a> {
    Add(&'a Value),
    Change(&'a Value),
    Remove(&'a str),
    Run(&'a str),
}

impl Edit<'_> {
    /// Does one item and returns the workflow to answer with.
    async fn item(&mut self, item: &Item<'_>) -> Result<Option<String>, Error> {
        let (tx, actor) = (self.tx, self.actor);
        match *item {
            Item::Add(add) => {
                let team = add["teamId"].as_str().unwrap();
                allow(tx, actor, team, "teamId").await?;
                let id = key(tx).await?;
                let name = add["name"].as_str().unwrap();
                tx.execute("INSERT INTO workflows(id,team_id,name,paused,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$5)",&[&id,&team,&name,&add["paused"].as_bool().unwrap_or(false),&self.now]).await?;
                let steps = self
                    .steps(&id, team, name, add["steps"].as_array().unwrap())
                    .await;
                if let Err(Error::Problems(_)) = steps {
                    tx.execute("DELETE FROM workflows WHERE id=$1", &[&id])
                        .await?;
                }
                steps.map(|()| Some(id))
            }
            Item::Change(change) => {
                let id = change["id"].as_str().unwrap();
                let (team, name) = self.existing(id, "change").await?;
                let name = change["name"].as_str().unwrap_or(&name);
                if let Some(steps) = change["steps"].as_array() {
                    self.steps(id, &team, name, steps).await?
                }
                // An edited workflow is listed last: the old read had no order, so it came out as stored.
                tx.execute(
                    "UPDATE workflows SET name=$2,paused=coalesce($3,paused),updated_at=$4,seq=DEFAULT WHERE id=$1",
                    &[&id, &name, &change["paused"].as_bool(), &self.now],
                )
                .await?;
                tx.execute("UPDATE plugin_contributions SET detached_at=$2,detached_by=$3 WHERE kind='workflow' AND entity_id=$1",&[&id,&self.now,&actor]).await?;
                Ok(Some(id.to_owned()))
            }
            Item::Remove(id) => {
                self.existing(id, "remove").await?;
                tx.execute("DELETE FROM workflows WHERE id=$1", &[&id])
                    .await?;
                Ok(None)
            }
            Item::Run(step) => {
                let (wf, effects) = alone(
                    tx,
                    Box::pin(fire(tx, step, Trigger::Manual(actor), &self.now)),
                )
                .await??;
                self.effects.events.extend(effects.events);
                self.effects.nudges.extend(effects.nudges);
                Ok(Some(wf))
            }
        }
    }

    /// The team and name of a workflow the asker may edit.
    async fn existing(&self, id: &str, path: &str) -> Result<(String, String), Error> {
        let row = self
            .tx
            .query_opt(
                "SELECT team_id,name FROM workflows WHERE id=$1 FOR UPDATE",
                &[&id],
            )
            .await?
            .ok_or_else(|| fail("not_found", format!("No workflow '{id}'."), path))?;
        let team: String = row.try_get(0)?;
        allow(self.tx, self.actor, &team, path).await?;
        Ok((team, row.try_get(1)?))
    }
}

/// Items are kept one by one: the first that fails ends the call and leaves the
/// earlier ones, so the answer and the effects come apart. The outer error means
/// nothing can be kept.
pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    at: OffsetDateTime,
) -> Result<(Result<Vec<Value>, Error>, Effects), Error> {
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
    let list = |op: &str| input[op].as_array().into_iter().flatten();
    let items = list("add")
        .map(Item::Add)
        .chain(list("change").map(Item::Change))
        .chain(list("remove").map(|id| Item::Remove(id.as_str().unwrap())))
        .chain(list("run").map(|id| Item::Run(id.as_str().unwrap())));
    let mut touched = Vec::new();
    for item in items {
        let before = (edit.effects.events.len(), edit.effects.nudges.len());
        // A refusal keeps what the item had saved before it; a failure does not.
        let done = alone(tx, async {
            match edit.item(&item).await {
                Err(Error::Problems(problems)) => Ok(Err(Error::Problems(problems))),
                done => done.map(Ok),
            }
        })
        .await?;
        match done {
            Ok(Ok(id)) => touched.extend(id),
            Ok(Err(refused)) => return Ok((Err(refused), edit.effects)),
            Err(failed) => {
                edit.effects.events.truncate(before.0);
                edit.effects.nudges.truncate(before.1);
                return Ok((Err(failed), edit.effects));
            }
        }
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
    .await
    .map_err(Error::from);
    Ok((views, edit.effects))
}
