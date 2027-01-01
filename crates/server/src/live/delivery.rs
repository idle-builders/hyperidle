//! The one task that delivers. It takes all that is queued, looks at the database once and hands
//! each connection its frames. It never waits for a connection.
use super::*;
use crate::changes::ANNOUNCE;
use crate::visibility::{self, Shared};
use hyperidle_pg::{Error, Transaction};

pub(super) enum Work {
    Idle,
    /// Some key stopped holding: who holds which is looked at again.
    KeysEnded,
    Changed {
        topic: String,
        thread: Option<String>,
    },
    /// Where `user` has their cursor in the document of `topic`, or that they have none.
    Cursor {
        topic: String,
        user: String,
        at: Option<(u64, u64)>,
    },
    /// A signal was kept for `to`, in the call `huddle`.
    Signal {
        id: i64,
        to: String,
        huddle: String,
    },
    /// What a connection asks for. It reads nothing more until it is answered.
    Asked(u64, Command),
}

pub(super) enum Command {
    Hello,
    Subscribe(String),
    Unsubscribe(String),
    Huddle(Option<String>),
    /// `at` is the version of the document and the byte of its body.
    Cursor {
        topic: String,
        at: Option<(u64, u64)>,
    },
    Signal {
        huddle: String,
        to: String,
        /// `None` if it cannot be passed on.
        frame: Option<Arc<str>>,
    },
}

pub(super) enum Out {
    Frame(Arc<str>),
    /// The command is done; this is what is said of it.
    Answer(Option<String>),
}

impl Out {
    pub(super) fn bytes(&self) -> usize {
        match self {
            Self::Frame(frame) => frame.len(),
            Self::Answer(_) => 0,
        }
    }
}

/// Sees that the task runs, anew if it ever failed.
pub(super) fn start(ws: &Workspace) {
    let mut open = ws.inbox.open();
    if !open.delivering {
        open.delivering = true;
        tokio::spawn(deliver(ws.clone()));
    }
}

/// Clear the running flag and close the connections together if delivery fails.
struct EndAll<'a>(Option<&'a Inbox>);
impl Drop for EndAll<'_> {
    fn drop(&mut self) {
        if let Some(inbox) = self.0 {
            let mut open = inbox.open();
            open.delivering = false;
            for connection in open.all.values_mut() {
                connection.out = None;
            }
        }
    }
}

async fn deliver(ws: Workspace) {
    let mut end = EndAll(Some(&ws.inbox));
    let mut queued = ws.inbox.queued.lock().await;
    let mut batch = Vec::new();
    while queued.recv_many(&mut batch, usize::MAX).await > 0 {
        let concerned = {
            let mut open = ws.inbox.open();
            open.waiting = 0;
            open.cursors = 0;
            if open.all.is_empty() {
                open.delivering = false;
                end.0 = None;
                return;
            }
            concerned(&open, &batch)
        };
        if !concerned.is_empty()
            && let Err(()) = look(&ws, &concerned, &mut batch).await
        {
            // What cannot be checked is not delivered; the client connects and reads again.
            let mut open = ws.inbox.open();
            for &id in concerned.keys() {
                open.end(id);
            }
        }
        batch.clear();
    }
}

/// The connections that something in `batch` is for or from, each with its person and key.
fn concerned(open: &Open, batch: &[Work]) -> HashMap<u64, (String, String)> {
    let mut calls = HashSet::new();
    let mut ids = HashSet::new();
    for work in batch {
        match work {
            Work::Idle => {}
            Work::KeysEnded => ids.extend(open.all.keys().copied()),
            Work::Changed { topic, .. } | Work::Cursor { topic, .. } => {
                if let Some(followers) = open.followers.get(topic.as_str()) {
                    ids.extend(followers.iter().copied());
                }
            }
            Work::Signal { to, huddle, .. } => {
                calls.insert((to.as_str(), huddle.as_str()));
            }
            Work::Asked(id, _) => {
                ids.insert(*id);
            }
        }
    }
    if !calls.is_empty() {
        for (&id, c) in &open.all {
            if let Some((huddle, _)) = &c.huddle
                && calls.contains(&(c.actor.as_str(), huddle.as_str()))
            {
                ids.insert(id);
            }
        }
    }
    ids.into_iter()
        .filter_map(|id| {
            open.all
                .get(&id)
                .map(|c| (id, (c.actor.clone(), c.hash.clone())))
        })
        .collect()
}

/// The connections of `topic` that are not to end, each with its person and key.
fn followers(inbox: &Inbox, topic: &str) -> Vec<(u64, String, String)> {
    let open = inbox.open();
    open.followers
        .get(topic)
        .into_iter()
        .flatten()
        .filter_map(|&id| {
            let c = open.all.get(&id)?;
            c.out.as_ref()?;
            Some((id, c.actor.clone(), c.hash.clone()))
        })
        .collect()
}

/// One snapshot, taken after everything in `batch` was queued.
async fn look(
    ws: &Workspace,
    concerned: &HashMap<u64, (String, String)>,
    batch: &mut Vec<Work>,
) -> Result<(), ()> {
    let mut db = ws.inbox.reader().await;
    let tx = ws.snapshot(&mut db, "", "").await.map_err(|_| ())?;
    // The deployment key is nobody's and is not looked up.
    let hashes: HashSet<&str> = concerned
        .values()
        .filter(|(actor, _)| !actor.is_empty())
        .map(|(_, hash)| hash.as_str())
        .collect();
    let hashes: Vec<&str> = hashes.into_iter().collect();
    let holders = if hashes.is_empty() {
        HashMap::new()
    } else {
        ws.holders_on(tx.client(), &hashes)
            .await
            .map_err(|error| crate::log_cause(&error))?
    };
    let coalesce = batch.len() > 64;
    let mut seen = Seen {
        tx,
        concerned,
        holders,
        shared: HashMap::new(),
        topics: HashMap::new(),
        threads: HashMap::new(),
        coalesce,
        sent: HashSet::new(),
    };
    for work in batch.drain(..) {
        match work {
            Work::Idle => {}
            Work::KeysEnded => {
                for (&id, (actor, hash)) in concerned {
                    if !seen.holds(actor, hash) {
                        ws.inbox.open().revoke(id);
                    }
                }
            }
            Work::Changed { topic, thread } => {
                seen.changed(&ws.inbox, topic, thread).await?;
            }
            Work::Cursor { topic, user, at } => {
                seen.cursor(&ws.inbox, &topic, &user, at).await?;
            }
            Work::Signal { id, to, huddle } => {
                seen.signal(ws, id, &to, &huddle)
                    .await
                    .map_err(|error| crate::log_cause(&error))?;
            }
            Work::Asked(id, command) => {
                let Some((actor, hash)) = concerned.get(&id) else {
                    continue;
                };
                if !seen.holds(actor, hash) {
                    ws.inbox.open().revoke(id);
                } else if let Err(error) = seen.asked(&ws.inbox, id, actor, command).await {
                    ws.inbox.open().end(id);
                    if seen.tx_aborted(&error) {
                        return Err(());
                    }
                }
            }
        }
    }
    Ok(())
}

/// What has been asked of the snapshot, so that each question is asked once.
struct Seen<'a> {
    tx: Transaction<'a>,
    /// The connections whose keys were looked up.
    concerned: &'a HashMap<u64, (String, String)>,
    /// Whose each key is.
    holders: HashMap<String, (String, Credential)>,
    /// What was learned about each conversation id without knowing who asks.
    shared: HashMap<String, Shared>,
    /// By person and topic, and by person and conversation.
    topics: HashMap<(String, String), bool>,
    threads: HashMap<(String, String), bool>,
    /// Coalesce duplicate content-free updates per connection on large backlog batches.
    coalesce: bool,
    sent: HashSet<(u64, String)>,
}

impl Seen<'_> {
    /// After an error of the database the snapshot answers nothing more, to nobody.
    fn tx_aborted(&self, error: &Error) -> bool {
        error.as_db_error().is_some() || self.tx.client().is_closed()
    }

    fn holds(&self, actor: &str, hash: &str) -> bool {
        actor.is_empty() || self.holders.get(hash).is_some_and(|(id, _)| id == actor)
    }

    async fn shared(&mut self, thread: &str) -> Result<&Shared, Error> {
        if !self.shared.contains_key(thread) {
            let row = visibility::of_everyone(self.tx.client(), thread)
                .await
                .inspect_err(|error| crate::log_cause(error))?;
            self.shared.insert(thread.to_owned(), row);
        }
        Ok(&self.shared[thread])
    }

    async fn may_follow(&mut self, actor: &str, topic: &str) -> Result<bool, Error> {
        if actor.is_empty() {
            return Ok(false);
        }
        if let Some(thread) = topic.strip_prefix("thread:") {
            match self.shared(thread).await? {
                Shared::Row(row) => return visibility::readable(row, actor, true),
                Shared::Missing => return Ok(false),
                Shared::Document => {}
            }
        }
        let key = (actor.to_owned(), topic.to_owned());
        if let Some(&known) = self.topics.get(&key) {
            return Ok(known);
        }
        let may = visibility::topic(self.tx.client(), actor, topic)
            .await
            .inspect_err(|error| crate::log_cause(error))?;
        self.topics.insert(key, may);
        Ok(may)
    }

    /// Whether a change in this conversation concerns `actor`: a private discussion of a
    /// document does not.
    async fn sees(&mut self, actor: &str, thread: &str) -> Result<bool, Error> {
        if matches!(self.shared(thread).await?, Shared::Row(_)) {
            return Ok(true);
        }
        let key = (actor.to_owned(), thread.to_owned());
        if let Some(&known) = self.threads.get(&key) {
            return Ok(known);
        }
        let sql = format!(
            "SELECT 1 FROM threads t WHERE t.id=$2 AND
                (t.host_kind <> 'document' OR EXISTS (
                  SELECT FROM documents d WHERE d.id=t.host_id AND {}))",
            crate::document_rows::VISIBLE
        );
        let sees = self
            .tx
            .query_opt(&sql, &[&actor, &thread])
            .await
            .inspect_err(|error| crate::log_cause(error))?
            .is_some();
        self.threads.insert(key, sees);
        Ok(sees)
    }

    async fn changed(
        &mut self,
        inbox: &Inbox,
        topic: String,
        thread: Option<String>,
    ) -> Result<(), ()> {
        let followers = followers(inbox, &topic);
        let frame: Arc<str> = Arc::from(json!({"type":"update","topic":topic}).to_string());
        // Skipping one private discussion must not drop the global subscription.
        let thread = thread.filter(|_| topic == "conversations" || topic.starts_with("task:"));
        for (id, actor, hash) in followers {
            if !self.holds(&actor, &hash) {
                inbox.open().revoke(id);
                continue;
            }
            if self.coalesce && self.sent.contains(&(id, topic.clone())) {
                continue;
            }
            let may = self.may_follow(&actor, &topic).await;
            match (may, &thread) {
                (Ok(true), Some(thread)) => match self.sees(&actor, thread).await {
                    Ok(true) => {}
                    Ok(false) => continue,
                    Err(error) => {
                        inbox.open().end(id);
                        if self.tx_aborted(&error) {
                            return Err(());
                        }
                        continue;
                    }
                },
                (Ok(true), None) => {}
                // Lost from sight: said once, then no longer followed.
                (Ok(false), _) => {
                    inbox.open().unfollow(id, &topic);
                }
                (Err(error), _) => {
                    inbox.open().end(id);
                    if self.tx_aborted(&error) {
                        return Err(());
                    }
                    continue;
                }
            }
            if self.coalesce {
                self.sent.insert((id, topic.clone()));
            }
            inbox.open().send(id, Out::Frame(frame.clone()));
        }
        Ok(())
    }

    /// Tells a cursor to who follows the typing and still sees the document. One whose queue is
    /// full misses it.
    async fn cursor(
        &mut self,
        inbox: &Inbox,
        topic: &str,
        user: &str,
        at: Option<(u64, u64)>,
    ) -> Result<(), ()> {
        let Some(document) = topic.strip_prefix("typing:") else {
            return Ok(());
        };
        let mut frame = json!({"type":"cursor","document":document,"user":user});
        if let Some((version, at)) = at {
            frame["version"] = version.into();
            frame["at"] = at.into();
        }
        let frame: Arc<str> = frame.to_string().into();
        for (id, actor, hash) in followers(inbox, topic) {
            if !self.holds(&actor, &hash) {
                inbox.open().revoke(id);
                continue;
            }
            match self.may_follow(&actor, topic).await {
                Ok(true) => inbox.open().push(id, Out::Frame(frame.clone()), true),
                Ok(false) => {}
                Err(error) => {
                    inbox.open().end(id);
                    if self.tx_aborted(&error) {
                        return Err(());
                    }
                }
            }
        }
        Ok(())
    }

    /// Hands a kept signal to the connections here that state its call. The row is read only
    /// if there are any.
    async fn signal(
        &mut self,
        ws: &Workspace,
        id: i64,
        to: &str,
        huddle: &str,
    ) -> Result<(), Error> {
        let receives = |c: &Connection| {
            c.out.is_some()
                && c.actor == to
                && c.huddle.as_ref().is_some_and(|(id, _)| id == huddle)
        };
        let receivers: Vec<_> = ws
            .inbox
            .open()
            .all
            .iter()
            .filter(|(id, c)| self.concerned.contains_key(id) && receives(c))
            .map(|(&id, _)| id)
            .collect();
        if receivers.is_empty() {
            return Ok(());
        }
        let sql = "SELECT sender,frame,sender_hash FROM signals WHERE id=$1 AND recipient=$2 AND huddle_id=$3";
        let Some(row) = self.tx.query_opt(sql, &[&id, &to, &huddle]).await? else {
            return Ok(());
        };
        let from: &str = row.try_get(0)?;
        if !ws
            .holder_on(self.tx.client(), row.try_get(2)?)
            .await?
            .is_some_and(|(user, _)| user == from)
            || !huddles::allowed(self.tx.client(), huddle, from, to).await?
        {
            return Ok(());
        }
        let frame: Arc<str> = row.try_get::<_, &str>(1)?.into();
        let mut open = ws.inbox.open();
        for receiver in receivers {
            let Some(c) = open.all.get(&receiver).filter(|c| receives(c)) else {
                continue;
            };
            if self.holds(to, &c.hash) {
                open.send_signal(receiver, Out::Frame(frame.clone()));
            } else {
                open.revoke(receiver);
            }
        }
        Ok(())
    }

    async fn asked(
        &mut self,
        inbox: &Inbox,
        id: u64,
        actor: &str,
        command: Command,
    ) -> Result<(), Error> {
        let answer = match command {
            Command::Hello => Some(json!({"type":"connected"})),
            Command::Subscribe(topic) => {
                let may = self.may_follow(actor, &topic).await?;
                if may {
                    if self.coalesce {
                        self.sent.remove(&(id, topic.clone()));
                    }
                    inbox.open().follow(id, topic.clone());
                } else {
                    inbox.open().unfollow(id, &topic);
                }
                Some(if may {
                    json!({"type":"subscribed","topic":topic})
                } else {
                    json!({"type":"forbidden","error":"forbidden","topic":topic})
                })
            }
            Command::Unsubscribe(topic) => {
                inbox.open().unfollow(id, &topic);
                Some(json!({"type":"unsubscribed","topic":topic}))
            }
            Command::Huddle(call) => {
                let huddle = if let Some(call) = call {
                    let sql =
                        "SELECT join_id FROM huddle_presence WHERE huddle_id=$1 AND user_id=$2";
                    let row = self.tx.query_opt(sql, &[&call, &actor]).await?;
                    row.map(|row| (call, row.get(0)))
                } else {
                    None
                };
                let left = inbox.open().all.get_mut(&id).and_then(|c| {
                    let before = std::mem::replace(&mut c.huddle, huddle);
                    before.filter(|b| c.huddle.as_ref() != Some(b))
                });
                if let Some(left) = left {
                    // Answered after it, so that nobody can pile them up.
                    let (inbox, actor) = (inbox.clone(), actor.to_owned());
                    tokio::spawn(async move {
                        inbox.clone().leave(left, actor).await;
                        inbox.open().send(id, Out::Answer(None));
                    });
                    return Ok(());
                }
                None
            }
            Command::Cursor { topic, at } => {
                // A subscription may outlive permission to read.
                let follows = inbox
                    .open()
                    .all
                    .get(&id)
                    .is_some_and(|c| c.topics.contains(topic.as_str()));
                if follows
                    && self.may_follow(actor, &topic).await?
                    && let payload = json!([topic, actor, at]).to_string()
                    && payload.len() < 8000
                {
                    let inbox = inbox.clone();
                    // As a signal: delivery does not wait for the write.
                    tokio::spawn(async move {
                        let db = inbox.db.read().await;
                        if let Err(error) = db.execute(ANNOUNCE, &[&vec![payload]]).await {
                            crate::log_cause(&error);
                        }
                        inbox.open().send(id, Out::Answer(None));
                    });
                    return Ok(());
                }
                None
            }
            Command::Signal { huddle, to, frame } => {
                let allowed = frame.is_some()
                    && !huddle.is_empty()
                    && !to.is_empty()
                    && huddles::allowed(self.tx.client(), &huddle, actor, &to)
                        .await
                        .inspect_err(|error| crate::log_cause(error))?;
                if allowed && let Some(frame) = frame {
                    // Written by a task of its own, so that delivery does not wait for it. The
                    // sender's next command is read only once this one is answered.
                    let inbox = inbox.clone();
                    let (from, hash) = self.concerned[&id].clone();
                    tokio::spawn(async move {
                        match inbox.keep_signal(&from, &to, &huddle, &frame, &hash).await {
                            Ok(()) => inbox.open().send(id, Out::Answer(None)),
                            Err(error) => {
                                crate::log_cause(&error);
                                inbox.open().end(id);
                            }
                        }
                    });
                    return Ok(());
                }
                Some(json!({"type":"signal_denied","huddleId":huddle}))
            }
        };
        inbox
            .open()
            .send(id, Out::Answer(answer.map(|a| a.to_string())));
        Ok(())
    }
}
