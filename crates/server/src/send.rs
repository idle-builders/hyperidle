use crate::{
    changes::{Effects, Error, problem, record_change},
    conversations::{MESSAGE, message},
    send_rules,
    send_target::Target,
};
use hyperidle_pg::{Row, Transaction};
use serde_json::{Value, json};

fn fail(code: &str, message: impl AsRef<str>) -> Error {
    problem(json!({"code":code,"message":message.as_ref()}))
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

/// Whether a repeat under the same key is the message already saved. Unlike the
/// old server, what that one added itself (mentions, a huddle) does not count.
fn same_body(kind: &str, mut stored: Value, candidate: &Value) -> bool {
    if kind == "huddle" {
        return crate::adjust_message::parse_huddle(&stored).is_some();
    }
    if kind == "plain"
        && let Some(saved) = stored.as_object_mut()
    {
        saved.remove("huddle");
        let given = candidate["refs"].as_array();
        if let Some(refs) = saved.get_mut("refs").and_then(Value::as_array_mut) {
            refs.retain(|r| r["kind"] != "mention" || given.is_some_and(|g| g.contains(r)));
            if refs.is_empty() && given.is_none() {
                saved.remove("refs");
            }
        }
    }
    stored == *candidate
}

/// The answer for a message row that is read after all else was written.
async fn output(
    tx: &Transaction<'_>,
    actor: &str,
    thread_id: &str,
    id: &str,
) -> Result<Value, Error> {
    let row = tx
        .query_one(
            &format!("SELECT {MESSAGE} FROM messages WHERE id=$1 AND thread_id=$2"),
            &[&id, &thread_id],
        )
        .await?;
    acknowledge(tx, actor, thread_id, &row).await
}

async fn acknowledge(
    tx: &Transaction<'_>,
    actor: &str,
    thread_id: &str,
    row: &Row,
) -> Result<Value, Error> {
    let thread = crate::conversations::thread_after_write(tx, actor, thread_id).await?;
    let payload: Value = serde_json::from_str(row.try_get("payload")?)
        .map_err(|e| crate::changes::unavailable(format!("stored message payload JSON: {e}")))?;
    Ok(json!({"thread":thread,"message":message(thread_id, row, payload)?}))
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
        let row = tx
            .query_opt(
                "SELECT payload FROM messages WHERE id=$1 AND thread_id=$2 AND type='review'",
                &[&id, &thread],
            )
            .await?;
        let review = row
            .as_ref()
            .map(|r| r.try_get::<_, &str>(0))
            .transpose()?
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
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
        changes: &mut Vec<crate::changes::Event>,
    ) -> Result<Vec<String>, Error> {
        let body = payload["text"]
            .as_str()
            .ok_or_else(|| crate::changes::unavailable("plain message payload missing text"))?;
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
                changes.push(crate::changes::Event::agent(&id, self.now));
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
        nudges: &mut Vec<String>,
    ) -> Result<bool, Error> {
        let mut resumes = false;
        let recipients=tx.query("SELECT u.id FROM users u WHERE kind='ai' AND role <> 'system' AND status IN ('active','idle')
    AND (u.id=$3 OR (u.id=ANY($2) AND u.id<>$1 AND (u.id=ANY($4) OR $5 OR
       (SELECT CASE WHEN pg_input_is_valid(payload,'jsonb')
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
            if tx.query_opt("INSERT INTO inbox(id,user_id,reason,key,object_id,change_id,created_at) VALUES(gen_random_uuid()::text,$1,$2,$3,$4,$5,$6) ON CONFLICT(user_id,key) DO NOTHING RETURNING id",&[&id,&reason,&key,&object,&change,&self.now]).await?.is_some(){
      nudges.push(id.to_owned());
    }
        }
        Ok(resumes)
    }
}

/// What the task's finish lines are, when it waits on this card.
async fn waiting(
    tx: &Transaction<'_>,
    task: &str,
    card: &str,
) -> Result<Option<Option<String>>, Error> {
    Ok(tx
        .query_opt(
            "SELECT done_when FROM tasks WHERE id=$1 AND state='review' AND review_message_id=$2",
            &[&task, &card],
        )
        .await?
        .map(|r| r.try_get(0))
        .transpose()?)
}

/// The edit a verdict makes to the task that waits on the card. Approving ticks
/// the review lines; with no agent coming back and nothing open, the task is done.
fn verdict_edit(task: &str, done_when: Option<String>, decision: &Value, resumes: bool) -> Value {
    if decision != "approve" {
        return json!({"id":task,"state":"in_progress"});
    }
    let mut lines = crate::task_rows::criteria(&json!(done_when));
    let mut met = true;
    for line in lines.as_array_mut().into_iter().flatten() {
        if line["by"] == "review" && line["state"] == "open" {
            line["state"] = json!("met");
        }
        met &= line["state"] == "met";
    }
    let state = if met && !resumes {
        "done"
    } else {
        "in_progress"
    };
    json!({"id":task,"doneWhen":lines,"state":state})
}

fn task_of(payload: &Value) -> Option<String> {
    payload["taskId"].as_str().map(str::to_owned)
}

pub async fn write(
    tx: &Transaction<'_>,
    actor: &str,
    input: &Value,
    run: &Value,
    now: &str,
) -> Result<(Value, Effects), Error> {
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
    let reply = payload["resolvesMessageId"].as_str().map(str::to_owned);
    let caller_task = caller.and_then(|r| text(r, "taskId"));
    if kind == "review" {
        let review_task = caller_task
            .or_else(|| payload["taskId"].as_str())
            .map(str::to_owned);
        if let Some(id) = review_task {
            payload["taskId"] = json!(id)
        } else if caller.is_some() {
            return Err(fail(
                "review_requires_task",
                "A review belongs to a task. Create the task first (create_task), do the work on it, then send the review with its taskId.",
            ));
        }
        reviewer(tx, &payload).await?;
    }
    // A card, edit or verdict may move a task, and the task graph is locked before the thread.
    if payload["taskId"].is_string() || edit.is_some() || kind == "verdict" {
        crate::task_edit::lock_graph(tx).await?;
    }
    let existed = matches!(target, Target::Existing(_));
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
        if let Some(r)=tx.query_opt("SELECT id,type,payload FROM messages WHERE thread_id=$1 AND sender_id=$2 AND client_key=$3",&[&thread,&actor,&key]).await?{
            if r.try_get::<_,&str>(1)?!=kind || !same_body(kind,serde_json::from_str(r.try_get(2)?).unwrap_or_default(),&payload){
                return Err(fail("idempotency_conflict","clientKey already used with a different payload"))
            }
            return Ok((output(tx,actor,&thread,r.try_get(0)?).await?, Effects::default()))
        }
    }
    // What the edited message was. Any message may become any other.
    let mut before = None;
    let mut was_review = false;
    let mut was_resolved = false;
    let mut withdrawn = None;
    if let Some(id) = edit {
        let r = tx
            .query_opt(
                "SELECT type,payload,sender_id,resolved_at FROM messages WHERE id=$1 AND thread_id=$2 FOR UPDATE",
                &[&id, &thread],
            )
            .await?
            .ok_or_else(|| fail("not_found", format!("Message {id} not found in this thread")))?;
        if r.try_get::<_, &str>(2)? != actor {
            return Err(fail(
                "not_your_message",
                "Only the author can edit a message.",
            ));
        }
        let old_kind: &str = r.try_get(0)?;
        let old: Value = serde_json::from_str(r.try_get(1)?).map_err(|e| {
            crate::changes::unavailable(format!("stored target message payload JSON: {e}"))
        })?;
        if old_kind == "huddle" {
            tx.execute("DELETE FROM huddle_presence WHERE huddle_id=$1 AND user_id IN
                (SELECT user_id FROM huddle_presence WHERE huddle_id=$1 ORDER BY user_id FOR UPDATE)", &[&id])
                .await?;
        }
        was_review = old_kind == "review";
        was_resolved = r.try_get::<_, Option<&str>>(3)?.is_some();
        if was_review && let Some(task) = task_of(&old) {
            // An edited card keeps the task it was filed for.
            if kind != "review" {
                withdrawn = Some(task);
            } else if payload["taskId"].is_null() {
                payload["taskId"] = json!(task);
            }
        }
        before = Some(json!({"messageId":id,"type":old_kind,"payload":old}));
    }
    if let (Some(item), Some(id)) = (input["review"]["producedItemId"].as_str(), caller_task) {
        if tx.query_opt("SELECT id FROM documents WHERE id=$1 AND parent_kind='task' AND parent_id=$2 FOR SHARE",&[&item,&id]).await?.is_none(){return Err(fail("produced_item_not_owned","The produced item is not parented to this task."))}
    }
    links(tx, actor, &thread, input, host, host_id).await?;
    // The old server checks a huddle only in a conversation that was there already.
    if kind == "huddle" && existed {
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
    }
    let mut asker = None;
    let mut card_task = None;
    if let Some(id) = &reply {
        let r = tx
            .query_opt(
                "SELECT type,payload,sender_id,thread_id FROM messages WHERE id=$1 FOR UPDATE",
                &[id],
            )
            .await?
            .ok_or_else(|| {
                fail(
                    "not_found",
                    "The message this reply resolves was not found.",
                )
            })?;
        let old_kind: &str = r.try_get(0)?;
        let old: Value = serde_json::from_str(r.try_get(1)?).map_err(|e| {
            crate::changes::unavailable(format!("stored target message payload JSON: {e}"))
        })?;
        let author: &str = r.try_get(2)?;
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
        }
        if r.try_get::<_, &str>(3)? != thread {
            return Err(fail(
                "verdict_foreign_review",
                "That message lives in a different thread.",
            ));
        }
        let issues = send_rules::resolves(input, old_kind, &old);
        if !issues.is_empty() {
            return Err(Error::Problems(issues));
        }
        asker = Some(author.to_owned());
        if kind == "verdict" {
            card_task = task_of(&old);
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
        // A huddle whose words were redacted has no end, and counts as live.
        let live=tx.query_opt("SELECT id FROM messages WHERE thread_id=$1 AND type='huddle' AND CASE WHEN pg_input_is_valid(payload,'jsonb') THEN coalesce(payload::jsonb->'endedAt','null'::jsonb)='null'::jsonb ELSE false END LIMIT 1",&[&thread]).await?;
        if kind == "huddle" {
            if existed && live.is_some() {
                return Err(fail(
                    "huddle_already_live",
                    "A huddle is already active in this thread. Join it instead.",
                ));
            }
            payload = json!({"startedAt":now,"endedAt":null,"people":[{"id":actor,"joinedAt":now,"leftAt":null}]});
        } else {
            mentioned = c.expand(tx, &mut payload, &mut changes).await?;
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
        tx.query_one(&format!("INSERT INTO messages(id,sender_id,thread_id,type,payload,client_key,created_at) VALUES(gen_random_uuid()::text,$1,$2,$3,$4,COALESCE($5,gen_random_uuid()::text),$6) RETURNING {MESSAGE}"),&[&actor,&thread,&kind,&payload.to_string(),&text(input,"clientKey"),&now]).await?
    };
    let id: &str = stored.try_get("id")?;
    if kind == "huddle" {
        tx.execute(crate::adjust::IN_CALL, &[&id, &actor]).await?;
    }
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
        if payload["decision"] != "reject" && !crate::conversations::has_active(tx, &thread).await?
        {
            resolved = Some(now)
        }
    }
    let mut after = json!({"messageId":id,"type":kind,"payload":payload,"clientKey":stored.try_get::<_,&str>("client_key")?,"createdAt":now});
    if original != c.members {
        after["members"] = json!(c.members)
    }
    tx.execute("UPDATE threads SET last_active_at=$2,resolved_at=$3,participants=COALESCE($4,participants) WHERE id=$1",&[&thread,&now,&resolved,&after.get("members").map(Value::to_string)]).await?;
    // Whoever asked hears of the answer itself, not again from a follow.
    let woke = asker.as_deref();
    let change = crate::changes::record_at(
        "thread", &thread, tx, actor, now, "message", before, after, woke,
    )
    .await?;
    // Asked for a task that no longer waits on this card, the asker has nothing to resume.
    let stale = match (&card_task, &reply) {
        (Some(task), Some(card)) => waiting(tx, task, card).await?.is_none(),
        _ => false,
    };
    let mut nudges = vec![];
    let resumes = if kind != "huddle" {
        c.deliver(
            tx,
            id,
            change.data["id"]
                .as_str()
                .ok_or_else(|| crate::changes::unavailable("message change missing id"))?,
            &mentioned,
            woke.zip(reply.as_deref()).filter(|_| !stale),
            &mut nudges,
        )
        .await?
    } else {
        false
    };
    changes.push(change);
    if resolved != previous {
        changes.push(
            crate::changes::record_at(
                "thread",
                &thread,
                tx,
                actor,
                now,
                "changed",
                Some(json!({"id":thread,"resolvedAt":previous})),
                json!({"id":thread,"resolvedAt":resolved,"lastActiveAt":now}),
                woke,
            )
            .await?,
        );
    }
    // The message stands; each step with its task is an edit that may be refused.
    let mut finished = vec![];
    if kind == "review"
        && !was_review
        && !was_resolved
        && let Some(task) = task_of(&payload)
    {
        let edit = json!({"id":task,"state":"review","reviewMessageId":id});
        finished.extend(
            crate::task_edit::from_message(tx, actor, &edit, now, &mut changes, &mut nudges)
                .await?,
        );
    }
    if let Some(task) = &withdrawn
        && waiting(tx, task, id).await?.is_some()
    {
        let edit = json!({"id":task,"state":"in_progress"});
        finished.extend(
            crate::task_edit::from_message(tx, actor, &edit, now, &mut changes, &mut nudges)
                .await?,
        );
    }
    if let (Some(task), Some(card)) = (&card_task, &reply)
        && let Some(done_when) = waiting(tx, task, card).await?
    {
        let edit = verdict_edit(task, done_when, &payload["decision"], resumes);
        finished.extend(
            crate::task_edit::from_message(tx, actor, &edit, now, &mut changes, &mut nudges)
                .await?,
        );
    }
    // The answer shows the message and its task's step; parents finish after it.
    // Nothing above writes to a new message again; an edited one is read back.
    let data = match edit {
        None => acknowledge(tx, actor, &thread, &stored).await?,
        Some(_) => output(tx, actor, &thread, id).await?,
    };
    for task in finished {
        crate::task_edit::finish_parents(tx, &task, now, &mut changes, &mut nudges).await?;
    }
    let effects = Effects {
        events: changes,
        nudges,
    };
    Ok((data, effects))
}
