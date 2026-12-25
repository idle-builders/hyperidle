use crate::{
    changes::{Error, problem, record_change},
    send_rules,
    send_target::Target,
};
use serde_json::{Value, json};
use tokio_postgres::Transaction;

pub struct Saved {
    pub data: Value,
    pub changes: Vec<crate::changes::Event>,
    pub nudges: Vec<(String, String)>,
}
fn fail(code: &str, message: impl AsRef<str>) -> Error {
    problem(json!({"code":code,"message":message.as_ref()}))
}
fn changed() -> Error {
    fail(
        "message_changed",
        "The message changed since you read it. Open the thread again and retry.",
    )
}
fn text<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().filter(|v| !v.is_empty())
}

async fn destination(
    tx: &Transaction<'_>,
    target: Target,
    actor: &str,
    now: &str,
    changes: &mut Vec<crate::changes::Event>,
) -> Result<String, Error> {
    match target {
        Target::Refused(p) => Err(problem(p)),
        Target::Existing(id) => Ok(id),
        Target::Create {
            host_kind,
            host_id,
            members,
            direct_key,
        } => {
            let created=tx.query_opt("INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,direct_key,pinned,last_active_at,created_at)
 VALUES(gen_random_uuid()::text,$1,$2,$3,$4,$5,false,$6,$6)
 ON CONFLICT(direct_key) WHERE direct_key IS NOT NULL DO NOTHING RETURNING id",&[&host_kind,&host_id,&actor,&json!(members).to_string(),&direct_key,&now]).await?;
            if let Some(row) = created {
                let id: String = row.try_get(0)?;
                let after = json!({"id":id,"hostKind":host_kind,"hostId":host_id,"initiatorId":actor,"members":members,"title":null,"pinned":false,"createdAt":now});
                changes
                    .push(record_change("thread", tx, actor, now, "created", None, after).await?);
                Ok(id)
            } else {
                Ok(tx
                    .query_one(
                        "SELECT id FROM threads WHERE direct_key=$1 FOR UPDATE",
                        &[&direct_key],
                    )
                    .await?
                    .try_get(0)?)
            }
        }
    }
}

fn same_body(kind: &str, mut stored: Value, candidate: &Value) -> bool {
    let Some(obj) = stored.as_object_mut() else {
        return false;
    };
    if obj.get("redacted") == Some(&Value::Bool(true)) {
        return false;
    }
    if kind == "verdict" {
        obj.remove("verdictEffect");
    }
    if kind == "plain" {
        obj.remove("huddle");
        if candidate.get("refs").is_none()
            && obj
                .get("refs")
                .and_then(Value::as_array)
                .is_some_and(|refs| refs.iter().all(|r| r["kind"] == "mention"))
        {
            obj.remove("refs");
        }
    }
    stored == *candidate
}

async fn output(
    tx: &Transaction<'_>,
    actor: &str,
    thread_id: &str,
    id: &str,
) -> Result<Value, Error> {
    let thread = crate::conversations::thread_after_write(tx, actor, thread_id).await?;
    let msg=tx.query_one("SELECT sender_id,type,client_key,resolved_at,deleted_at,redacted_at,created_at,payload,md5(payload) FROM messages WHERE id=$1 AND thread_id=$2",&[&id,&thread_id]).await?;
    let p: Value = serde_json::from_str(msg.try_get(7)?).map_err(|_| Error::Unavailable)?;
    let mut data = json!({"thread":thread,"message":{"id":id,"threadId":thread_id,"senderId":msg.try_get::<_,&str>(0)?,"type":msg.try_get::<_,&str>(1)?,"clientKey":msg.try_get::<_,&str>(2)?,"resolvedAt":msg.try_get::<_,Option<&str>>(3)?,"deletedAt":msg.try_get::<_,Option<&str>>(4)?,"redactedAt":msg.try_get::<_,Option<&str>>(5)?,"createdAt":msg.try_get::<_,&str>(6)?,"version":msg.try_get::<_,&str>(8)?,"payload":p}});
    if data["message"]["type"] == "verdict"
        && matches!(
            p["verdictEffect"].as_str(),
            Some("standalone" | "current" | "historical")
        )
    {
        data["verdictEffect"] = p["verdictEffect"].clone();
    }
    Ok(data)
}

async fn reviewer(tx: &Transaction<'_>, review: &Value) -> Result<(), Error> {
    if let Some(id) = review["reviewer"].as_str() {
        let Some(user) = tx
            .query_opt("SELECT kind,name FROM users WHERE id=$1", &[&id])
            .await?
        else {
            return Err(problem(
                json!({"code":"reviewer_not_found","message":format!("No user has the id \"{id}\". Pass the reviewer's user id, not their name — or leave reviewer out so anyone in the thread can review it."),"path":"review.reviewer"}),
            ));
        };
        if user.try_get::<_, &str>(0)? != "human" {
            let name = user.try_get::<_, &str>(1)?;
            return Err(problem(
                json!({"code":"reviewer_not_human","message":format!("{name} is an agent and cannot give a verdict. Address the review to a person — or leave reviewer out so anyone in the thread can review it."),"path":"review.reviewer"}),
            ));
        }
    }
    Ok(())
}

async fn links(
    tx: &Transaction<'_>,
    actor: &str,
    thread: &str,
    input: &Value,
    host: &str,
    host_id: &str,
) -> Result<(), Error> {
    let anchor = &input["anchor"];
    let anchor_review = text(anchor, "review");
    if let Some(id) = anchor_review.or_else(|| text(&input["review"], "previousReviewId")) {
        let row=tx.query_opt("SELECT payload FROM messages WHERE id=$1 AND thread_id=$2 AND type='review' AND redacted_at IS NULL AND deleted_at IS NULL",&[&id,&thread]).await?;
        let review = row
            .as_ref()
            .map(|r| r.try_get::<_, &str>(0))
            .transpose()?
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .filter(|p| p["redacted"] != true)
            .and_then(|p| crate::input::parse_fields(crate::review_fields::REVIEW, p).ok());
        let Some(review) = review else {
            return Err(problem(if anchor_review.is_some() {
                json!({"code":"anchor_review_unknown","message":"That review is not in this thread.","path":"anchor.review"})
            } else {
                json!({"code":"previous_review_unknown","message":"The round this one follows must be a review in this thread.","path":"review.previousReviewId"})
            }));
        };
        if anchor_review.is_some() {
            if let Some(p) = send_rules::pin_problem(
                anchor,
                review["parts"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default(),
                "anchor",
            ) {
                return Err(problem(p));
            }
        }
    }
    if !anchor.is_null() && anchor_review.is_none() {
        let doc = if host == "document" {
            let sql = format!(
                "SELECT body FROM documents d WHERE d.id=$2 AND {}",
                crate::document_rows::VISIBLE
            );
            tx.query_opt(&sql, &[&actor, &host_id]).await?
        } else {
            None
        };
        let Some(row) = doc else {
            return Err(problem(
                json!({"code":"anchor_needs_review","message":"A comment points at a part of a review, or at the text of the document this conversation is about.","path":"anchor"}),
            ));
        };
        if anchor["part"] != host_id {
            return Err(problem(
                json!({"code":"anchor_part_not_document","message":"A comment on a document points at that document.","path":"anchor.part"}),
            ));
        }
        let spot = &anchor["spot"];
        if spot["kind"] != "range" {
            return Err(problem(
                json!({"code":"anchor_needs_range","message":"A comment on a document points at a stretch of its text.","path":"anchor.spot"}),
            ));
        }
        let end = spot["end"].as_f64().unwrap();
        if spot["start"].as_f64().unwrap() >= end
            || end > row.try_get::<_, &str>(0)?.encode_utf16().count() as f64
        {
            return Err(problem(
                json!({"code":"pin_range_outside","message":"The range must start before it ends, inside the text.","path":"anchor.spot"}),
            ));
        }
    }
    Ok(())
}

struct Conversation<'a> {
    id: &'a str,
    host: &'a str,
    host_id: &'a str,
    actor: &'a str,
    now: &'a str,
    members: Vec<String>,
}

impl Conversation<'_> {
    async fn expand(
        &mut self,
        tx: &Transaction<'_>,
        payload: &mut Value,
    ) -> Result<Vec<String>, Error> {
        let body = payload["text"].as_str().ok_or(Error::Unavailable)?;
        if !body.contains('@') {
            return Ok(vec![]);
        }
        let mut users = vec![];
        for r in tx.query("SELECT id,name,role,run FROM users", &[]).await? {
            users.push(json!({"id":r.try_get::<_,&str>(0)?,"name":r.try_get::<_,&str>(1)?,"role":r.try_get::<_,&str>(2)?,"run":r.try_get::<_,bool>(3)?}));
        }
        let mut found = crate::mentions::resolve(
            body,
            payload["refs"]
                .as_array()
                .map(Vec::as_slice)
                .unwrap_or_default(),
            &self.members,
            self.actor,
            &users,
            self.actor == "system:propagation"
                && payload["refs"]
                    .as_array()
                    .is_some_and(|refs| refs.iter().any(|r| r["kind"] == "mention")),
        );
        if !found.programs.is_empty() {
            let ctx=tx.query_one("SELECT (SELECT team_id FROM user_teams WHERE user_id=$1 ORDER BY team_id LIMIT 1),(SELECT discipline FROM users WHERE id=$2 AND $3='agent')",&[&self.actor,&self.host_id,&self.host]).await?;
            let team = if self.host == "team" {
                Some(self.host_id)
            } else {
                ctx.try_get(0)?
            };
            for (i, program, discipline) in found.programs {
                let retired =
                    crate::program_run::retire(tx, self.actor, &self.members, &program).await?;
                found.mentioned.retain(|id| !retired.contains(id));
                let id = crate::program_run::create(
                    tx,
                    self.actor,
                    team,
                    &program,
                    discipline.as_deref().or(ctx.try_get(1)?),
                    (self.host == "document").then_some(self.host_id),
                    self.now,
                )
                .await?;
                found.refs[i]["identityId"] = json!(id);
                found.added.push(id.clone());
                found.mentioned.push(id);
            }
        }
        for id in found.added {
            if !self.members.contains(&id) {
                self.members.push(id)
            }
        }
        if !found.refs.is_empty() {
            payload["refs"] = json!(found.refs)
        }
        Ok(found.mentioned)
    }

    async fn deliver(
        &self,
        tx: &Transaction<'_>,
        message: &str,
        change: &str,
        mentioned: &[String],
        reply: Option<(&str, &str)>,
        nudges: &mut Vec<(String, String)>,
    ) -> Result<bool, Error> {
        let mut resumes = false;
        let recipients=tx.query("SELECT u.id FROM users u WHERE kind='ai' AND role <> 'system' AND status IN ('active','idle')
    AND (u.id=$3 OR (u.id=ANY($2) AND u.id<>$1 AND (u.id=ANY($4) OR $5 OR
       (SELECT CASE WHEN redacted_at IS NULL AND pg_input_is_valid(payload,'jsonb')
         THEN payload::jsonb->'refs' @> jsonb_build_array(jsonb_build_object('kind','mention','identityId',$1::text)) ELSE false END
        FROM messages WHERE thread_id=$6 AND sender_id=u.id AND deleted_at IS NULL ORDER BY created_at DESC,id DESC LIMIT 1))))
    ORDER BY (u.id=$3) DESC,u.id FOR SHARE",&[&self.actor,&self.members,&reply.map(|(id,_)|id),&mentioned,&(self.members.len()==2 && self.members.iter().any(|id|id==self.actor)),&self.id]).await?;
        for r in recipients {
            let id: &str = r.try_get(0)?;
            if !crate::adjust::readable(tx, id, self.host, self.host_id).await? {
                continue;
            }
            let (reason, key, object) =
                if let Some((_, target)) = reply.filter(|(sender, _)| *sender == id) {
                    resumes = true;
                    ("review_answered", format!("review:{target}"), target)
                } else {
                    ("message", format!("message:{message}"), self.id)
                };
            if let Some(row)=tx.query_opt("INSERT INTO inbox(id,user_id,reason,key,object_id,change_id,created_at) VALUES(gen_random_uuid()::text,$1,$2,$3,$4,$5,$6) ON CONFLICT(user_id,key) DO NOTHING RETURNING id",&[&id,&reason,&key,&object,&change,&self.now]).await?{
      nudges.push((id.to_owned(),row.try_get(0)?));
    }
        }
        Ok(resumes)
    }
}

struct ReviewTask {
    id: String,
    state: String,
    current: Option<String>,
    raw_review: Option<String>,
    raw_done_when: Option<String>,
    criteria: Value,
    owner: Option<String>,
    dependencies: Option<String>,
    updated_at: String,
}
impl ReviewTask {
    async fn lock(tx: &Transaction<'_>, id: &str) -> Result<Option<Self>, Error> {
        let Some(r) = tx
            .query_opt(
                "SELECT state,review_message_id,done_when,owner_agent_id,dependencies,updated_at FROM tasks WHERE id=$1 FOR UPDATE",
                &[&id],
            )
            .await?
        else {
            return Ok(None);
        };
        let state: String = r.try_get(0)?;
        let raw_review: Option<String> = r.try_get(1)?;
        let raw_done_when: Option<String> = r.try_get(2)?;
        Ok(Some(Self {
            id: id.into(),
            current: (state == "review").then(|| raw_review.clone()).flatten(),
            raw_review,
            criteria: crate::task_rows::criteria(&json!(raw_done_when)),
            raw_done_when,
            state,
            owner: r.try_get(3)?,
            dependencies: r.try_get(4)?,
            updated_at: r.try_get(5)?,
        }))
    }
    async fn apply(
        mut self,
        tx: &Transaction<'_>,
        actor: &str,
        now: &str,
        review: &str,
        action: &str,
        resumes: bool,
        events: &mut Vec<crate::changes::Event>,
        nudges: &mut Vec<(String, String)>,
    ) -> Result<(), Error> {
        if action != "submit" && self.current.as_deref() != Some(review) {
            return Ok(());
        }
        let mut new_done_when = None;
        let next_review = (action == "submit").then_some(review);
        let state = match action {
            "submit" => {
                if self.state == "done" && actor == "system:propagation" {
                    return Ok(());
                }
                if matches!(self.state.as_str(), "done" | "killed") {
                    return Err(problem(
                        json!({"code":"invalid_transition","message":format!("A task cannot move from \"{}\" to \"review\".",self.state),"path":"state"}),
                    ));
                }
                "review"
            }
            "approve" => {
                let old = self.criteria.clone();
                let lines = self.criteria.as_array_mut().ok_or(Error::Unavailable)?;
                for line in lines.iter_mut() {
                    if line["by"] == "review" && line["state"] == "open" {
                        line["state"] = json!("met")
                    }
                }
                let done = lines.iter().all(|line| line["state"] == "met");
                if old != self.criteria {
                    new_done_when = Some(self.criteria.to_string());
                }
                if done && !resumes {
                    "done"
                } else {
                    "in_progress"
                }
            }
            _ => "in_progress",
        };
        if state == "in_progress" && self.state != "in_progress" {
            let deps = hyperidle_domain::dependencies::parse_task_dependencies(
                self.dependencies.as_deref(),
            )
            .unwrap_or_default();
            if !deps.is_empty()
                && tx
                    .query_one(
                        "SELECT EXISTS(SELECT 1 FROM unnest($1::text[]) AS dep(id) LEFT JOIN tasks t ON t.id=dep.id WHERE t.state IS DISTINCT FROM 'done')",
                        &[&deps],
                    )
                    .await?
                    .try_get::<_, bool>(0)?
            {
                return Err(problem(
                    json!({"code":"dependency_blocked","message":"This task is waiting on a dependency that has not finished.","path":"state"}),
                ));
            }
        }
        if state == "done" && self.state != "done"
            && let Some(owner) = self.owner.as_deref()
            && tx
                .query_opt(
                    "UPDATE users SET status='retired' WHERE id=$1 AND run RETURNING kind='ai'",
                    &[&owner],
                )
                .await?
                .is_some_and(|r| r.try_get::<_, bool>(0).unwrap_or(false))
            && let Some(row) = tx
                .query_opt(
                    "INSERT INTO inbox(id,user_id,reason,key,object_id,change_id,created_at) VALUES(gen_random_uuid()::text,$1,'task_stop',$2,$3,NULL,$4) ON CONFLICT(user_id,key) DO NOTHING RETURNING id",
                    &[&owner, &format!("task-stop:{}:{now}", self.id), &self.id, &now],
                )
                .await?
        {
            nudges.push((owner.to_owned(), row.try_get(0)?));
        }
        let mut before = json!({"id":self.id});
        let mut after = json!({"id":self.id});
        if self.state != state {
            before["state"] = json!(self.state);
            after["state"] = json!(state);
        }
        if self.raw_review.as_deref() != next_review {
            before["reviewMessageId"] = json!(self.raw_review);
            after["reviewMessageId"] = json!(next_review);
        }
        if let Some(ref updated) = new_done_when {
            before["doneWhen"] = json!(self.raw_done_when);
            after["doneWhen"] = json!(updated);
        }
        if self.updated_at != now {
            before["updatedAt"] = json!(self.updated_at);
            after["updatedAt"] = json!(now);
        }
        tx.execute("UPDATE tasks SET state=$2,review_message_id=$3,done_when=COALESCE($4,done_when),updated_at=$5 WHERE id=$1",&[&self.id,&state,&next_review,&new_done_when,&now]).await?;
        events.push(record_change("task", tx, actor, now, "changed", Some(before), after).await?);
        if state == "done" && self.state != "done" {
            crate::task_edit::completed(tx, &self.id, now, events, nudges).await?;
        }
        Ok(())
    }
}

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    run: &Value,
    now: &str,
) -> Result<Saved, Error> {
    let human = tx
        .query_one("SELECT kind FROM users WHERE id=$1", &[&actor])
        .await?
        .try_get::<_, &str>(0)?
        == "human";
    let caller = (!human && text(run, "sessionId").is_some()).then_some(run);
    let issues = send_rules::problems(input, caller.is_some());
    if !issues.is_empty() {
        return Err(Error::Problems(issues));
    }
    let target = crate::send_target::resolve(tx, actor, input, caller).await?;
    if let Target::Refused(p) = target {
        return Err(problem(p));
    }
    let (kind, mut payload) = send_rules::body(input);
    let edit = text(input, "messageId");
    let reply = text(&payload, "resolvesMessageId").map(str::to_owned);
    let caller_task = caller.and_then(|r| text(r, "taskId"));
    let mut task_id = None;
    if kind == "review" {
        let review_task = caller_task
            .or_else(|| text(&payload, "taskId"))
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
        if let Some(id) = &review_task {
            payload["taskId"] = json!(id)
        } else if caller.is_some() {
            return Err(fail(
                "review_requires_task",
                "A review belongs to a task. Create the task first (edit_task), do the work on it, then send the review with its taskId.",
            ));
        }
        reviewer(tx, &payload).await?;
        if edit.is_none() {
            task_id = review_task;
        }
    }
    // Lock the task first, then verify the message still links to it under the thread lock.
    let prior_id = edit
        .filter(|_| kind == "plain")
        .or_else(|| reply.as_deref().filter(|_| kind == "verdict"));
    if let Some(id) = prior_id {
        if let Some(r) = tx
            .query_opt(
                "SELECT payload FROM messages WHERE id=$1 AND type='review' AND deleted_at IS NULL AND redacted_at IS NULL",
                &[&id],
            )
            .await?
        {
            task_id = serde_json::from_str::<Value>(r.try_get(0)?)
                .ok()
                .filter(|p| p["redacted"] != true)
                .and_then(|p| {
                    text(&p, "taskId")
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_owned)
                });
        }
    }
    let task = match &task_id {
        Some(id) => {
            crate::task_edit::lock_graph(tx).await?;
            ReviewTask::lock(tx, id).await?
        }
        None => None,
    };
    let mut changes = vec![];
    let thread = destination(tx, target, actor, now, &mut changes).await?;
    let missing = || fail("not_found", format!("Thread {thread} not found"));
    let row=tx.query_opt("SELECT host_kind,host_id,participants,deleted_at,resolved_at FROM threads WHERE id=$1 FOR UPDATE",&[&thread]).await?.ok_or_else(missing)?;
    let host = row.try_get(0)?;
    let host_id = row.try_get(1)?;
    let original = crate::conversations::participants(row.try_get(2)?);
    if actor != "system:propagation" {
        if !crate::adjust::readable(tx, actor, host, host_id).await? {
            return Err(missing());
        }
        if !hyperidle_domain::access::can_read_thread(
            actor,
            host,
            &original.iter().map(String::as_str).collect::<Vec<_>>(),
            Some(true),
        ) {
            return Err(fail("not_a_member", "You are not a member of this thread."));
        }
    }
    if row.try_get::<_, Option<&str>>(3)?.is_some() {
        return Err(fail("thread_deleted", "This thread was deleted."));
    }
    let previous: Option<&str> = row.try_get(4)?;
    if let (None, Some(key)) = (edit, text(input, "clientKey")) {
        if let Some(r)=tx.query_opt("SELECT id,type,payload,deleted_at,redacted_at FROM messages WHERE thread_id=$1 AND sender_id=$2 AND client_key=$3",&[&thread,&actor,&key]).await?{
   if r.try_get::<_,&str>(1)?!=kind || r.try_get::<_,Option<&str>>(3)?.is_some() || r.try_get::<_,Option<&str>>(4)?.is_some() || !same_body(kind,serde_json::from_str(r.try_get(2)?).unwrap_or_default(),&payload){
    return Err(fail("idempotency_conflict","clientKey already used with a different payload"))
   }
   return Ok(Saved{data:output(tx,actor,&thread,r.try_get(0)?).await?,changes:vec![],nudges:vec![]})
  }
    }
    if let (Some(item), Some(id)) = (input["review"]["producedItemId"].as_str(), caller_task) {
        if tx.query_opt("SELECT id FROM documents WHERE id=$1 AND parent_kind='task' AND parent_id=$2 FOR SHARE",&[&item,&id]).await?.is_none(){return Err(fail("produced_item_not_owned","The produced item is not parented to this task."))}
    }
    links(tx, actor, &thread, input, host, host_id).await?;
    let mut before = None;
    let mut asker = None;
    let mut historical = false;
    if let Some(id) = edit.or(reply.as_deref()) {
        let target=tx.query_opt("SELECT type,payload,sender_id,resolved_at,deleted_at,redacted_at,thread_id,md5(payload) FROM messages WHERE id=$1 FOR UPDATE",&[&id]).await?;
        let missing_message = || {
            fail(
                "not_found",
                format!("Message {id} not found in this thread"),
            )
        };
        let r = target.ok_or_else(|| {
            if edit.is_some() {
                missing_message()
            } else {
                fail(
                    "not_found",
                    "The message this reply resolves was not found.",
                )
            }
        })?;
        let old_kind: &str = r.try_get(0)?;
        let old: Value = serde_json::from_str(r.try_get(1)?).map_err(|_| changed())?;
        let author: &str = r.try_get(2)?;
        if r.try_get::<_, &str>(6)? != thread {
            return Err(if edit.is_some() {
                missing_message()
            } else {
                fail(
                    "verdict_foreign_review",
                    "That message lives in a different thread.",
                )
            });
        }
        if edit.is_some() && author != actor {
            return Err(fail(
                "not_your_message",
                "Only the author can edit a message.",
            ));
        }
        if r.try_get::<_, Option<&str>>(4)?.is_some()
            || r.try_get::<_, Option<&str>>(5)?.is_some()
            || old["redacted"] == true
        {
            return Err(changed());
        }
        if prior_id.is_some()
            && task_id.as_deref()
                != (old_kind == "review")
                    .then(|| text(&old, "taskId").filter(|s| !s.trim().is_empty()))
                    .flatten()
        {
            return Err(changed());
        }
        if edit.is_some() {
            if kind != "plain"
                || !(old_kind == "plain"
                    || (old_kind == "review" && r.try_get::<_, Option<&str>>(3)?.is_none()))
            {
                return Err(fail(
                    "message_immutable",
                    "This submitted message cannot be edited.",
                ));
            }
            let Some(version) = text(input, "version") else {
                return Err(fail(
                    "overwrite_needs_version",
                    "Pass the version of the message you are editing. open_thread shows it.",
                ));
            };
            if version != r.try_get::<_, &str>(7)? {
                return Err(changed());
            }
            before = Some(json!({"messageId":id,"type":old_kind,"payload":old}));
        } else {
            if kind == "verdict" {
                if !human {
                    return Err(fail(
                        "verdict_not_human",
                        "Only a human may give a verdict.",
                    ));
                }
                if author == actor {
                    return Err(fail("verdict_self", "You cannot verdict your own review."));
                }
                historical = task_id.is_some()
                    && task.as_ref().and_then(|t| t.current.as_deref()) != Some(id);
                payload["verdictEffect"] = json!(if historical {
                    "historical"
                } else if task_id.is_some() {
                    "current"
                } else {
                    "standalone"
                });
            }
            let issues = send_rules::resolves(input, old_kind, &old);
            if !issues.is_empty() {
                return Err(Error::Problems(issues));
            }
            asker = Some(author.to_owned());
        }
    }
    let mut c = Conversation {
        id: &thread,
        host,
        host_id,
        actor,
        now,
        members: original.clone(),
    };
    if actor != "system:propagation" && !c.members.iter().any(|id| id == actor) {
        c.members.push(actor.to_owned())
    }
    let mut mentioned = vec![];
    if kind == "huddle" || (kind == "plain" && payload["format"] != "html") {
        let live=tx.query_opt("SELECT id FROM messages WHERE thread_id=$1 AND type='huddle' AND deleted_at IS NULL AND redacted_at IS NULL AND CASE WHEN pg_input_is_valid(payload,'jsonb') THEN (payload::jsonb->'endedAt'='null'::jsonb AND payload::jsonb->'redacted' IS DISTINCT FROM 'true'::jsonb) ELSE false END LIMIT 1",&[&thread]).await?;
        if kind == "huddle" {
            if !human {
                return Err(fail("huddle_not_human", "Only a human may start a huddle."));
            }
            if tx
                .query_opt(
                    "SELECT id FROM users WHERE id=ANY($1) AND id<>$2 AND kind='human' LIMIT 1",
                    &[&original, &actor],
                )
                .await?
                .is_none()
            {
                return Err(fail(
                    "huddle_no_other_human",
                    "A huddle requires at least one other human member.",
                ));
            }
            if live.is_some() {
                return Err(fail(
                    "huddle_already_live",
                    "A huddle is already active in this thread. Join it instead.",
                ));
            }
            payload = json!({"startedAt":now,"endedAt":null,"people":[{"id":actor,"joinedAt":now,"leftAt":null}]});
        } else {
            mentioned = c.expand(tx, &mut payload).await?;
            if let Some(h) = live {
                payload["huddle"] = json!(h.try_get::<_, &str>(0)?)
            }
        }
    }
    let stored = if let Some(id) = edit {
        tx.query_one(
            "UPDATE messages SET type=$2,payload=$3 WHERE id=$1 RETURNING id,client_key",
            &[&id, &kind, &payload.to_string()],
        )
        .await?
    } else {
        tx.query_one("INSERT INTO messages(id,sender_id,thread_id,type,payload,client_key,created_at) VALUES(gen_random_uuid()::text,$1,$2,$3,$4,COALESCE($5,gen_random_uuid()::text),$6) RETURNING id,client_key",&[&actor,&thread,&kind,&payload.to_string(),&text(input,"clientKey"),&now]).await?
    };
    let id: &str = stored.try_get(0)?;
    let mut resolved = None;
    if let Some(target) = &reply {
        if tx
            .execute(
                "UPDATE messages SET resolved_at=$2 WHERE id=$1 AND resolved_at IS NULL",
                &[&target, &now],
            )
            .await?
            == 0
        {
            return Err(fail("verdict_race", "This review was already resolved."));
        }
        if historical {
            resolved = previous
        } else if payload["decision"] != "reject"
            && !crate::conversations::has_active(tx, &thread).await?
        {
            resolved = Some(now)
        }
    }
    let mut after = json!({"messageId":id,"type":kind,"payload":payload,"clientKey":stored.try_get::<_,&str>(1)?,"createdAt":now});
    if original != c.members {
        after["members"] = json!(c.members)
    }
    tx.execute("UPDATE threads SET last_active_at=$2,resolved_at=$3,participants=COALESCE($4,participants) WHERE id=$1",&[&thread,&now,&resolved,&after.get("members").map(Value::to_string)]).await?;
    let change =
        crate::changes::record_at("thread", &thread, tx, actor, now, "message", before, after)
            .await?;
    let mut nudges = vec![];
    let resumes = if !historical && kind != "huddle" {
        c.deliver(
            tx,
            id,
            change.data["id"].as_str().ok_or(Error::Unavailable)?,
            &mentioned,
            asker.as_deref().zip(reply.as_deref()),
            &mut nudges,
        )
        .await?
    } else {
        false
    };
    changes.push(change);
    if resolved != previous {
        changes.push(
            record_change(
                "thread",
                tx,
                actor,
                now,
                "changed",
                Some(json!({"id":thread,"resolvedAt":previous})),
                json!({"id":thread,"resolvedAt":resolved,"lastActiveAt":now}),
            )
            .await?,
        );
    }
    if let Some(task) = task {
        let action = if kind == "review" {
            "submit"
        } else {
            payload["decision"].as_str().unwrap_or("withdraw")
        };
        task.apply(
            tx,
            actor,
            now,
            reply.as_deref().unwrap_or(id),
            action,
            resumes,
            &mut changes,
            &mut nudges,
        )
        .await?;
    } else if kind == "review"
        && let Some(task) = task_id
    {
        return Err(fail("not_found", format!("Task {task} not found")));
    }
    Ok(Saved {
        data: output(tx, actor, &thread, id).await?,
        changes,
        nudges,
    })
}
