//! The profile lock lives on the same connection as recovery and admission.
use crate::CancellationToken;
use crate::Server;
use crate::{
    Agent, Bridge, Input, Run, Steer, Turn,
    actions::Actions,
    delivery, inbox, notices,
    ownership::{self, Owner, later},
    pauses::Pauses,
    pool::{Pool, Refusal},
    queue::{self, Lease},
    retry::*,
    sessions::{self, ResultOfTurn},
};
use hyperidle_pg::blocking::Client;
use hyperidle_storage::keys::{AgentRunnerKeyRow, load_held_agent_runner_keys};
use std::{
    collections::HashSet,
    io,
    path::{Path, PathBuf},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant},
};
use tokio::{
    runtime::Runtime,
    sync::{mpsc, oneshot},
    task::JoinHandle,
};

#[cfg(test)]
struct TurnRequest {
    pub agent: crate::Agent,
    pub prompt: String,
    pub space: PathBuf,
    pub steer: crate::Steer,
    pub cancel: CancellationToken,
}

#[cfg(test)]
type TurnFuture = std::pin::Pin<Box<dyn std::future::Future<Output = io::Result<Turn>> + Send>>;

#[derive(Clone)]
enum Executor {
    Live,
    #[cfg(test)]
    Custom(Arc<dyn Fn(TurnRequest) -> TurnFuture + Send + Sync>),
}

#[derive(Debug)]
pub enum Error {
    Busy,
    Revoked,
    Database,
    Unavailable,
    Runtime,
}
impl From<hyperidle_pg::blocking::Error> for Error {
    fn from(_: hyperidle_pg::blocking::Error) -> Self {
        Self::Database
    }
}
impl From<queue::Error> for Error {
    fn from(_: queue::Error) -> Self {
        Self::Database
    }
}
impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Runtime
    }
}
type Result<T> = std::result::Result<T, Error>;

const LEASE_MS: i32 = 30_000;
/// On quitting, give the last save only a short moment so a hung server cannot stall exit.
const QUIT_SAVE_LIMIT: Duration = Duration::from_secs(2);
/// The longest the runner goes without looking at everything: a wake can be lost.
const FULL_LOOK: Duration = Duration::from_secs(30);

/// The reason kept for a run that is given up on, cut to the old length.
fn shown_reason(message: &str) -> String {
    let mut units = 0;
    let cut = message.char_indices().find(|(_, c)| {
        units += c.len_utf16();
        units > 120
    });
    match cut {
        Some((end, _)) => format!("{}…", &message[..end]),
        None if message.is_empty() => "unknown reason".into(),
        None => message.into(),
    }
}

fn inbox_failed(agent: &str, error: &str) {
    hyperidle_domain::log::error(
        "agent-orchestration.runner",
        "inbox pass failed; the rows wait for the next one",
        serde_json::json!({"agentId": agent, "error": error}),
    );
}
fn map_owner_error(err: ownership::Error) -> Error {
    match err {
        ownership::Error::Storage(_) => Error::Database,
        _ => Error::Unavailable,
    }
}

fn usage_tokens(usage: Option<&serde_json::Value>) -> Option<String> {
    let map = usage?.as_object()?;
    if !map.values().all(|v| v.as_u64().is_some())
        || !map.values().any(|v| v.as_u64().is_some_and(|n| n > 0))
    {
        return None;
    }
    Some(serde_json::Value::Object(map.clone()).to_string())
}

fn read_note_file(work: &Path, name: &str) -> std::result::Result<Option<String>, ()> {
    let file = work.join(name);
    match std::fs::symlink_metadata(&file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_file() => std::fs::read_to_string(file).map(Some).map_err(|_| ()),
        _ => Err(()),
    }
}

/// The notes a run leaves for the next one on its task, however it ended.
fn handover(root: &Path) -> Option<String> {
    let work = root.join("work");
    if !std::fs::symlink_metadata(&work).is_ok_and(|meta| meta.is_dir()) {
        return None;
    }
    for name in ["session-notes.md", "task-notes.md"] {
        match read_note_file(&work, name) {
            Ok(None) => continue,
            Err(()) => return None,
            Ok(Some(body)) => {
                return (!crate::context_text::trim(&body).is_empty()).then_some(body);
            }
        }
    }
    None
}

/// Where a document lying directly in `knowledge/` hangs: the run's task or conversation.
fn hangs_under(lease: &Lease) -> Option<serde_json::Value> {
    let named =
        |kind: &str, id: &str| (!id.is_empty()).then(|| serde_json::json!({"kind":kind,"id":id}));
    lease
        .task
        .as_deref()
        .and_then(|id| named("task", id))
        .or_else(|| {
            let said: serde_json::Value = serde_json::from_str(&lease.correlation).ok()?;
            named("thread", said["threadId"].as_str()?)
        })
}

/// Pre-run folder setup failed (attaching linked folders or `git init`): fail immediately without retry.
#[derive(Debug)]
struct SetupFailed(io::Error);
impl std::error::Error for SetupFailed {}
impl std::fmt::Display for SetupFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

fn failure_outcome(error: &io::Error) -> Outcome {
    if error
        .get_ref()
        .is_some_and(|cause| cause.is::<crate::returns::NotReturned>())
    {
        Outcome::NotReturned
    } else {
        Outcome::Crashed
    }
}

struct Wake(Arc<tokio::sync::Notify>);
impl Drop for Wake {
    fn drop(&mut self) {
        self.0.notify_one();
    }
}

struct Active {
    lease: Lease,
    session: String,
    cancel: CancellationToken,
    turn: JoinHandle<io::Result<Turn>>,
    harness: &'static str,
    space: PathBuf,
    thread: Option<String>,
    input: mpsc::UnboundedSender<Input>,
    /// Set while the program takes input.
    open: Arc<AtomicBool>,
}
impl Active {
    fn reach(&self) -> inbox::Reach {
        inbox::Reach {
            request: self.lease.id.clone(),
            agent: self.lease.agent.clone(),
            session: self.session.clone(),
            thread: self.thread.clone(),
            input: self.input.clone(),
            open: self.open.clone(),
        }
    }
}
mod cleanup;
mod live;
mod writeback;
pub struct Worker {
    revoked: bool,
    live: live::Live,
    /// When everything was last looked at; `None` asks the next look to.
    full_at: Option<Instant>,
    person: String,
    owner: Owner,
    runtime: Option<Runtime>,
    local: Arc<hyperidle_pg::Client>,
    addr: Server,
    root: PathBuf,
    active: Vec<Active>,
    pool: Pool,
    pauses: Pauses,
    inbox: inbox::Memory,
    /// Retired runs whose key goes back once the cleanup under way ends.
    releasing: Vec<AgentRunnerKeyRow>,
    /// Chat notices on their way, so that a slow server holds up no tick.
    notices: Vec<JoinHandle<()>>,
    desktop: Arc<dyn Fn(&str)>,
    /// Agents whose person heard that no program is signed in; a run that goes well forgets it.
    unsigned: HashSet<String>,
    executor: Executor,
    cleanup: Option<JoinHandle<()>>,
    cleanup_cancel: CancellationToken,
    /// Cancelled once nothing of this person may be saved any more.
    saving: CancellationToken,
    /// Cancelled when the runner itself is shutting down, bounding the final save.
    quitting: CancellationToken,
    /// Something happened that may have finished a task.
    cleanup_due: bool,
    cleaned: Instant,
    #[cfg(target_os = "macos")]
    awake: Option<crate::awake::Awake>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        if let Some(rt) = self.runtime.as_ref() {
            self.live.stop(rt);
        }
        // Sudden loss: runs end without their last save.
        self.saving.cancel();
        for a in &self.active {
            a.cancel.cancel();
        }
        if let Some(rt) = self.runtime.as_ref() {
            for a in self.active.drain(..) {
                let _ = rt.block_on(a.turn);
            }
        }
        self.cleanup_cancel.cancel();
        self.finish_cleanup();
        // Drop runs on sudden loss (dead server/DB); never hang waiting on notice HTTP timeouts.
        if let Some(rt) = self.runtime.take() {
            rt.shutdown_background();
        }
    }
}

impl Worker {
    pub fn open(url: &str, addr: impl Into<Server>, person: &str, root: &Path) -> Result<Self> {
        Self::open_inner(url, addr.into(), person, root, Executor::Live)
    }
    #[cfg(test)]
    fn open_with<F, Fut>(
        url: &str,
        addr: impl Into<Server>,
        person: &str,
        root: &Path,
        run: F,
    ) -> Result<Self>
    where
        F: Fn(TurnRequest) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = io::Result<Turn>> + Send + 'static,
    {
        Self::open_inner(
            url,
            addr.into(),
            person,
            root,
            Executor::Custom(Arc::new(move |req| Box::pin(run(req)))),
        )
    }
    fn open_inner(
        url: &str,
        addr: Server,
        person: &str,
        root: &Path,
        executor: Executor,
    ) -> Result<Self> {
        let mut db = Client::connect(url)?;
        if !db
            .query_one(
                "SELECT pg_try_advisory_lock(106517,hashtext(COALESCE(current_schema(),'')))",
                &[],
            )?
            .try_get::<_, bool>(0)?
        {
            return Err(Error::Busy);
        }
        let mut owner = Owner::open(db, addr.clone(), person).map_err(map_owner_error)?;
        let runtime = Runtime::new()?;
        let (local, driver) = runtime.block_on(hyperidle_pg::connect(url))?;
        runtime.spawn(driver);
        sessions::recover(&mut owner.db, &ownership::now())?;
        let pool = match executor {
            Executor::Live => Pool::discover(),
            #[cfg(test)]
            Executor::Custom(_) => {
                Pool::new(&[crate::Program::Claude, crate::Program::Codex], None)
            }
        };
        Ok(Self {
            pool,
            pauses: Pauses::default(),
            revoked: false,
            owner,
            person: person.to_owned(),
            live: live::Live::default(),
            full_at: None,
            runtime: Some(runtime),
            local: Arc::new(local),
            addr,
            root: root.into(),
            active: vec![],
            inbox: inbox::Memory::default(),
            releasing: vec![],
            notices: vec![],
            desktop: Arc::new(notices::desktop),
            unsigned: HashSet::new(),
            executor,
            cleanup: None,
            cleanup_cancel: CancellationToken::new(),
            saving: CancellationToken::new(),
            quitting: CancellationToken::new(),
            cleanup_due: true,
            cleaned: Instant::now(),
            #[cfg(target_os = "macos")]
            awake: None,
        })
    }
    /// The process's one runtime, for what the program itself waits on.
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.rt().handle().clone()
    }
    fn rt(&self) -> &Runtime {
        self.runtime.as_ref().expect("worker runtime active")
    }
    fn cancel_claimed(&mut self, lease: &Lease) -> Result<()> {
        self.owner.db.execute(
            "UPDATE agent_session_requests
             SET status='cancelled',claimed_by=NULL,claimed_at=NULL,claim_token=NULL,claim_expires_at=NULL,updated_at=$3
             WHERE id=$1 AND status='claimed' AND claim_token=$2",
            &[&lease.id, &lease.token, &ownership::now()],
        )?;
        Ok(())
    }
    /// Starts every request that is due and can run, oldest first.
    fn drain(&mut self, now: Instant) -> Result<()> {
        let (mut agents, mut requests) = (vec![], vec![]);
        loop {
            let Some(lease) = queue::claim(
                &mut self.owner.db,
                "runner",
                None,
                LEASE_MS,
                &agents,
                &requests,
            )?
            else {
                return Ok(());
            };
            let harness: Option<String> = self
                .owner
                .db
                .query_opt(
                    "SELECT harness_type FROM agent_run_config WHERE agent_user_id=$1",
                    &[&lease.agent],
                )?
                .map(|row| row.try_get(0))
                .transpose()?
                .flatten();
            let harness = harness.as_deref().unwrap_or("unknown");
            let scopes = [
                format!("account:{harness}"),
                "network:runner".into(),
                format!("network:provider:{harness}"),
                format!("agent:{}", lease.agent),
            ];
            let scopes: Vec<&str> = scopes.iter().map(String::as_str).collect();
            if !self.pauses.check_and_open_probe(&scopes, &lease.id, now) {
                queue::release(&mut self.owner.db, &lease)?;
                agents.push(lease.agent);
                continue;
            }
            let id = lease.id.clone();
            let started = self.launch(lease, &mut agents, &mut requests);
            if !matches!(started, Ok(true)) {
                self.pauses.release_probe(&id);
            }
            started?;
        }
    }
    fn launch(
        &mut self,
        lease: Lease,
        agents: &mut Vec<String>,
        requests: &mut Vec<String>,
    ) -> Result<bool> {
        let Some(owner_token) = self
            .owner
            .cancellation(&lease.agent)
            .filter(|token| !token.is_cancelled())
        else {
            self.cancel_claimed(&lease)?;
            return Ok(false);
        };
        let cancel = owner_token.child_token();
        let held = self
            .owner
            .db
            .query_opt(
                "SELECT FROM agent_runner_keys WHERE agent_id=$1 AND moved_away=0",
                &[&lease.agent],
            )?
            .is_some();
        if !held {
            self.cancel_claimed(&lease)?;
            return Ok(false);
        }
        if !queue::renew(&mut self.owner.db, &lease, LEASE_MS)? {
            return Ok(false);
        }
        let config = &lease.payload["agentConfig"];
        if config["kind"] != "ai" || !["active", "idle"].iter().any(|s| config["status"] == *s) {
            let reason = format!(
                "Agent '{}' is not a runnable AI agent (deactivated after admission was baked)",
                lease.agent
            );
            return self.refuse(&lease, "TargetAgentNotRunnableError", &reason);
        }
        let config = match crate::spaces::resolve(&mut self.owner.db, &self.root, &lease) {
            Ok(config) => config,
            Err(crate::spaces::Error::Storage(e)) => return Err(e.into()),
            Err(err) => return self.refuse(&lease, "Error", &err.to_string()),
        };
        let provider = config.model_provider.unwrap_or_default();
        let slot = match self.pool.select(
            config.harness.as_deref(),
            Some(provider.as_str()).filter(|p| !p.is_empty()),
        ) {
            Ok(slot) => slot,
            Err(Refusal::Full) => {
                sessions::wait(&mut self.owner.db, &lease, &ownership::now())?;
                agents.push(lease.agent);
                return Ok(false);
            }
            Err(Refusal::Never(name, reason)) => {
                if name == "NoEligibleHarnessError" {
                    agents.push(lease.agent.clone());
                }
                return self.refuse(&lease, name, &reason);
            }
        };
        let program = slot.program;
        let mut settings = Agent {
            space: Some(config.root),
            own_login: config.login == "own",
            model: config.model.unwrap_or_default(),
            model_provider: provider,
            options: config.model_options,
        };
        let space = config.path;
        if cancel.is_cancelled() {
            self.cancel_claimed(&lease)?;
            return Ok(false);
        }
        let at = ownership::now();
        let Some(session) = sessions::admit(
            &mut self.owner.db,
            &lease,
            "default",
            &space.to_string_lossy(),
            &at,
        )?
        else {
            requests.push(lease.id);
            return Ok(false);
        };
        let prepared = crate::context::prepare(&space, &session, &at, &lease)
            .and_then(|p| Ok((p, writeback::Files::open(&space, hangs_under(&lease))?)));
        let (prompt, mut files) = match prepared {
            Ok(prepared) => prepared,
            Err(e) => {
                let reason = e.to_string();
                if !sessions::settle(
                    &mut self.owner.db,
                    &lease.id,
                    &session,
                    ResultOfTurn::Failed {
                        reason: &reason,
                        error: Some(&reason),
                        tokens: None,
                    },
                    None,
                    &ownership::now(),
                )? {
                    return Err(Error::Database);
                }
                self.could_not_start(&lease, &reason)?;
                return Ok(false);
            }
        };
        let local = self.local.clone();
        let addr = self.addr.clone();
        let agent = lease.agent.clone();
        let id = session.clone();
        let task = lease
            .task
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let payload = lease.payload.clone();
        let resume = payload["resume"]["harnessSessionId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        // As in the old app, a run picked up again after a verdict takes no model options.
        if resume.is_some() {
            settings.options = None;
        }
        let token = cancel.clone();
        let executor = self.executor.clone();
        let turn_space = space.clone();
        let owner_folder = self.owner_folder(&payload)?;
        let saving = self.saving.clone();
        let quitting = self.quitting.clone();
        let ready = self.live.ready.clone();
        let thread = payload["callingThreadId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let (input, inbox) = mpsc::unbounded_channel();
        let open = Arc::new(AtomicBool::new(false));
        let taking = open.clone();
        let turn = self.rt().spawn(async move {
            let _wake = Wake(ready);
            let (agent_space, folder) = (settings.space.clone(), turn_space.clone());
            tokio::task::spawn_blocking(move || {
                if let Some(space) = agent_space {
                    crate::mounts::mount(&space, &folder, owner_folder.as_deref())?;
                }
                crate::mounts::init_repository(&folder)
            })
            .await
            .map_err(|e| io::Error::other(SetupFailed(io::Error::other(e))))?
            .map_err(|e| io::Error::other(SetupFailed(e)))?;
            let (started, native) = oneshot::channel::<String>();
            let (db, row) = (local.clone(), id.clone());
            // Kept at once: an answer can arrive, or the runner stop, while the program still runs.
            let record = tokio::spawn(async move {
                let Ok(native) = native.await else {
                    return;
                };
                if db
                    .execute(
                        "UPDATE sessions SET harness_session_id=$2 WHERE id=$1",
                        &[&row, &native],
                    )
                    .await
                    .is_err()
                {
                    hyperidle_domain::log::warn(
                        "run-orchestration.session-provisioner",
                        "Could not record the program's session",
                        serde_json::Value::Null,
                    );
                }
            });
            let actions = Actions::new(
                local.clone(),
                addr,
                &agent,
                &id,
                task.as_deref(),
                payload["callingThreadId"].as_str(),
            )
            .map_err(io::Error::other)?;
            let steer = Steer {
                gate: actions.gate.clone(),
                inbox,
                open: taking,
                started: Some(started),
                quit: quitting.clone(),
            };
            let bridge = Bridge::open(actions.clone(), Some(actions.gate.clone())).await?;
            let ended = CancellationToken::new();
            let program_run = async {
                let result = match executor {
                    Executor::Live => {
                        Run {
                            program,
                            space: &turn_space,
                            bridge: &bridge,
                            agent: &settings,
                        }
                        .steered(
                            Path::new(program.binary()),
                            &prompt,
                            resume.as_deref(),
                            token.clone(),
                            steer,
                        )
                        .await
                    }
                    #[cfg(test)]
                    Executor::Custom(run) => {
                        run(TurnRequest {
                            agent: settings,
                            space: turn_space.clone(),
                            steer,
                            prompt,
                            cancel: token.clone(),
                        })
                        .await
                    }
                };
                let _ = record.await;
                bridge.stop().await;
                drop(slot);
                ended.cancel();
                result
            };
            let follow = async {
                let run = files.follow(&actions, &local, &id, &ended);
                tokio::pin!(run);
                tokio::select! {
                    _ = &mut run => {}
                    _ = saving.cancelled() => {}
                    _ = owner_token.cancelled() => {}
                    _ = async {
                        quitting.cancelled().await;
                        tokio::time::sleep(QUIT_SAVE_LIMIT).await;
                    } => {}
                }
            };
            let (result, _) = tokio::join!(program_run, follow);
            if let Err(err) = &result
                && actions.gate.returned()
            {
                let usage = crate::error_usage(err).cloned();
                return Err(io::Error::other(crate::returns::Returned { usage }));
            }
            result
        });
        self.active.push(Active {
            lease,
            session,
            cancel,
            turn,
            harness: program.harness(),
            space,
            thread,
            input,
            open,
        });
        Ok(true)
    }
    fn refuse(&mut self, lease: &Lease, name: &str, reason: &str) -> Result<bool> {
        sessions::refuse(&mut self.owner.db, lease, name, reason, &ownership::now())?;
        if name == "NoEligibleHarnessError" && self.unsigned.insert(lease.agent.clone()) {
            self.paused("No agent program is signed in. Install Claude Code and sign in to it.");
        }
        let reason = match name {
            "TargetAgentNotRunnableError" => "It is switched off right now.",
            _ => reason,
        };
        self.could_not_start(lease, reason)?;
        Ok(false)
    }
    fn paused(&self, reason: &str) {
        (self.desktop)(&format!("An agent is paused — {reason}"));
    }
    /// Sends a notice with the agent's key, off the tick's thread.
    fn tell(
        &mut self,
        agent: &str,
        send: impl FnOnce(&Server, &str) + Send + 'static,
    ) -> Result<()> {
        let held = self.owner.db.query_opt(
            "SELECT agent_key FROM agent_runner_keys WHERE agent_id=$1 AND moved_away=0",
            &[&agent],
        )?;
        if let Some(row) = held {
            let (addr, key): (_, String) = (self.addr.clone(), row.try_get(0)?);
            self.post_notice(move || send(&addr, &key));
        }
        Ok(())
    }
    fn post_notice(&mut self, send: impl FnOnce() + Send + 'static) {
        self.notices.retain(|job| !job.is_finished());
        self.notices.push(self.rt().spawn_blocking(send));
    }
    fn finish_notices(&mut self) {
        let jobs: Vec<_> = self.notices.drain(..).collect();
        for job in jobs {
            let _ = self.rt().block_on(job);
        }
    }
    /// For a run that never began. A task shows it by itself.
    fn could_not_start(&mut self, lease: &Lease, reason: &str) -> Result<()> {
        hyperidle_domain::log::warn(
            "runner",
            "agent run refused admission",
            serde_json::json!({"agentId": lease.agent, "reason": reason}),
        );
        let thread = lease.payload["callingThreadId"]
            .as_str()
            .filter(|_| lease.source_kind == "assistant");
        let Some(thread) = thread.map(str::to_owned) else {
            return Ok(());
        };
        let (agent, source, reason) = (
            lease.agent.clone(),
            lease.source_id.clone(),
            reason.to_owned(),
        );
        self.tell(&lease.agent, move |addr, key| {
            notices::could_not_start(addr, key, &agent, &thread, &source, &reason)
        })
    }
    /// For a run that is over for good.
    fn could_not_finish(&mut self, lease: &Lease, reason: &str) -> Result<()> {
        hyperidle_domain::log::warn(
            "runner",
            "run permanently failed for task",
            serde_json::json!({"agentId": lease.agent, "failureReason": reason}),
        );
        let thread = lease
            .stream
            .strip_prefix("thread:")
            .filter(|_| lease.source_kind == "assistant");
        let Some(thread) = thread.map(str::to_owned) else {
            return Ok(());
        };
        let (agent, source, reason) = (
            lease.agent.clone(),
            lease.source_id.clone(),
            reason.to_owned(),
        );
        self.tell(&lease.agent, move |addr, key| {
            notices::could_not_finish(addr, key, &agent, &thread, &source, &reason)
        })
    }
    /// Where the task owner last worked, for a helper that shares the owner's repository copies.
    fn owner_folder(&mut self, payload: &serde_json::Value) -> Result<Option<PathBuf>> {
        let share = &payload["shareRepoOf"];
        let (Some(task), Some(agent)) = (share["taskId"].as_str(), share["agentId"].as_str())
        else {
            return Ok(None);
        };
        let row = self.owner.db.query_opt(
            "SELECT sandbox_snapshot FROM sessions WHERE task_id=$1 AND agent_id=$2
             ORDER BY started_at DESC LIMIT 1",
            &[&task, &agent],
        )?;
        let folder: Option<String> = row.map(|r| r.try_get(0)).transpose()?.flatten();
        Ok(folder.filter(|f| !f.is_empty()).map(PathBuf::from))
    }
    /// Whether a retired run still has live work or unsent reports that need its key.
    fn retired_busy(&mut self, agent: &str) -> Result<bool> {
        Ok(self
            .owner
            .db
            .query_one(
                "SELECT EXISTS(SELECT FROM sessions WHERE agent_id=$1 AND state='active')
                     OR EXISTS(SELECT FROM agent_session_requests
                               WHERE agent_id=$1 AND status='running')
                     OR EXISTS(SELECT FROM pending_session_reports WHERE agent_id=$1)",
                &[&agent],
            )?
            .try_get(0)?)
    }
    /// After each look at the inboxes, as the old runner did: at once when something happened,
    /// else every half minute. Git works off the tick's thread.
    fn start_cleanup(&mut self, keys: Vec<AgentRunnerKeyRow>) -> Result<()> {
        if let Some(job) = &self.cleanup {
            if !job.is_finished() {
                return Ok(());
            }
            self.cleanup = None;
            self.cleaned = Instant::now();
        }
        self.inbox
            .retired
            .retain(|id| keys.iter().any(|k| k.agent_id == *id));
        let mut ready = vec![];
        for key in &keys {
            if self.inbox.retired.contains(&key.agent_id) && !self.retired_busy(&key.agent_id)? {
                ready.push(key.clone());
            }
        }
        if !(self.cleanup_due
            || !ready.is_empty()
            || self.cleaned.elapsed() >= Duration::from_secs(30))
        {
            return Ok(());
        }
        // A retired run's finished folders go while its key still opens the task.
        for key in &ready {
            self.inbox.retired.remove(&key.agent_id);
        }
        self.releasing = ready;
        self.cleanup_due = false;
        self.cleaned = Instant::now();
        let (db, addr, cancel) = (
            self.local.clone(),
            self.addr.clone(),
            self.cleanup_cancel.clone(),
        );
        let wake = (!self.releasing.is_empty()).then(|| self.live.ready.clone());
        self.cleanup = Some(self.rt().spawn_blocking(move || {
            let _wake = wake.map(Wake);
            cleanup::run(&db, &addr, &keys, &cancel);
        }));
        Ok(())
    }
    /// Gives back the keys of retired runs that have nothing running any more.
    fn release_retired(&mut self) -> Result<bool> {
        if self.cleanup.as_ref().is_some_and(|job| !job.is_finished()) {
            return Ok(false);
        }
        let mut released = false;
        for held in std::mem::take(&mut self.releasing) {
            if !self.retired_busy(&held.agent_id)?
                && self
                    .owner
                    .release(&held.agent_id, &held.agent_key)
                    .map_err(map_owner_error)?
            {
                self.inbox.retired.remove(&held.agent_id);
                released = true;
            } else {
                self.inbox.retired.insert(held.agent_id);
            }
        }
        Ok(released)
    }
    fn finish_cleanup(&mut self) {
        if let Some(job) = self.cleanup.take()
            && let Some(rt) = self.runtime.as_ref()
        {
            let _ = rt.block_on(job);
        }
    }
    fn collect(&mut self, shutdown: bool, now: Instant) -> Result<()> {
        let mut first_err: Option<Error> = None;
        for index in (0..self.active.len()).rev() {
            let db_stopped = if shutdown {
                true
            } else {
                match self.owner.db.query_opt(
                    "SELECT FROM agent_session_requests WHERE id=$1 AND status='running' AND termination_reason IS NULL",
                    &[&self.active[index].lease.id],
                ) {
                    Ok(row) => row.is_none(),
                    Err(err) => {
                        first_err.get_or_insert(err.into());
                        false
                    }
                }
            };
            if db_stopped {
                self.active[index].cancel.cancel();
            }
            if !shutdown && !self.active[index].turn.is_finished() {
                continue;
            }
            // Kept in the order the runs started: a message goes to the newest.
            let a = self.active.remove(index);
            self.cleanup_due = true;
            let result = self
                .rt()
                .block_on(a.turn)
                .unwrap_or_else(|_| Err(io::Error::other("Program task stopped")));
            let at = ownership::now();
            let ownership_lost = self.owner.cancellation(&a.lease.agent).is_none();
            let (message, after, reason);
            let (mut gave_up, mut never_began) = (None, None);
            let tokens = match &result {
                Ok(turn) => usage_tokens(turn.usage.as_ref()),
                Err(err) => usage_tokens(crate::error_usage(err)),
            };
            let outcome = match &result {
                Ok(turn) if !shutdown && !ownership_lost && !turn.id.is_empty() => {
                    ResultOfTurn::Completed {
                        program_id: &turn.id,
                        tokens: tokens.as_deref(),
                    }
                }
                _ if a.cancel.is_cancelled() || shutdown || ownership_lost => {
                    ResultOfTurn::Stopped {
                        tokens: tokens.as_deref(),
                    }
                }
                Err(e)
                    if e.get_ref()
                        .is_some_and(|c| c.is::<crate::returns::Returned>()) =>
                {
                    ResultOfTurn::Stopped {
                        tokens: tokens.as_deref(),
                    }
                }
                Ok(_) => ResultOfTurn::Failed {
                    reason: "Missing program session id",
                    error: Some("Missing program session id"),
                    tokens: tokens.as_deref(),
                },
                Err(e) => {
                    message = e.to_string();
                    if e.get_ref().is_some_and(|c| c.is::<SetupFailed>()) {
                        never_began = Some(message.clone());
                        ResultOfTurn::Failed {
                            reason: &message,
                            error: Some(&message),
                            tokens: tokens.as_deref(),
                        }
                    } else {
                        let decision = decide(RetryInput {
                            failure: FailureInput {
                                outcome: failure_outcome(e),
                                error_name: None,
                                error_message: (!message.is_empty()).then_some(message.as_str()),
                            },
                            agent_id: &a.lease.agent,
                            harness_type: Some(a.harness),
                            attempt_count: i64::from(a.lease.attempt),
                            previous_error: a.lease.previous_error.as_deref(),
                        });
                        hyperidle_domain::log::error(
                            "run-orchestration.runtime",
                            "Agent run failed",
                            serde_json::json!({
                                "agentId": a.lease.agent,
                                "sessionId": a.session,
                                "error": message,
                            }),
                        );
                        let mut pause_notice = None;
                        let again = match decision {
                            RetryDecision::GiveUp { failure_reason } => Err(failure_reason),
                            RetryDecision::Requeue {
                                backoff_ms,
                                previous_error,
                            } => Ok((backoff_ms, previous_error.is_some())),
                            RetryDecision::Pause {
                                scope,
                                backoff_ms,
                                notice,
                            } => {
                                let scope = match scope {
                                    PauseScope::Account(harness) => {
                                        format!("account:{}", harness.unwrap_or("unknown"))
                                    }
                                    PauseScope::NetworkRunner => "network:runner".into(),
                                    PauseScope::NetworkProvider(harness) => {
                                        format!("network:provider:{harness}")
                                    }
                                    PauseScope::Agent(agent) => format!("agent:{agent}"),
                                };
                                self.pauses
                                    .pause(&scope, Duration::from_millis(backoff_ms), now);
                                pause_notice = notice.filter(|_| self.pauses.tell(&scope));
                                Ok((backoff_ms, false))
                            }
                        };
                        match pause_notice {
                            Some(Notice::Account) => {
                                let reason = shown_reason(&message);
                                hyperidle_domain::log::warn(
                                    "runner",
                                    "account trouble paused agent",
                                    serde_json::json!({"agentId": a.lease.agent, "reason": reason}),
                                );
                                self.paused(&reason)
                            }
                            Some(Notice::Agent) => gave_up = Some(shown_reason(&message)),
                            None => {}
                        }
                        match again {
                            Err(given) => {
                                reason =
                                    given.map_or_else(|| shown_reason(&message), str::to_owned);
                                gave_up = Some(reason.clone());
                                ResultOfTurn::Failed {
                                    reason: &reason,
                                    error: (given.is_none() && !message.is_empty())
                                        .then_some(message.as_str()),
                                    tokens: tokens.as_deref(),
                                }
                            }
                            Ok((backoff_ms, remember)) => {
                                after = later(Duration::from_millis(backoff_ms));
                                ResultOfTurn::Retry {
                                    after: &after,
                                    error: &message,
                                    remember,
                                    tokens: tokens.as_deref(),
                                }
                            }
                        }
                    }
                }
            };
            // A run that went well lifts what paused it.
            if matches!(
                outcome,
                ResultOfTurn::Completed { .. } | ResultOfTurn::Stopped { .. }
            ) {
                self.unsigned.remove(&a.lease.agent);
                self.pauses.delete(&format!("agent:{}", a.lease.agent));
                self.pauses.probe_succeeded(&a.lease.id, a.harness);
            }
            self.pauses.release_probe(&a.lease.id);
            let notes = handover(&a.space);
            match sessions::settle(
                &mut self.owner.db,
                &a.lease.id,
                &a.session,
                outcome,
                notes.as_deref(),
                &at,
            ) {
                Ok(true) => {
                    let told = never_began
                        .map(|why| self.could_not_start(&a.lease, &why))
                        .or_else(|| gave_up.map(|why| self.could_not_finish(&a.lease, &why)));
                    if let Some(Err(err)) = told {
                        hyperidle_domain::log::warn(
                            "runner",
                            "could not post admission-failed notice",
                            serde_json::json!({"error": format!("{err:?}")}),
                        );
                    }
                }
                Ok(false) => {
                    first_err.get_or_insert(Error::Database);
                }
                Err(err) => {
                    first_err.get_or_insert(err.into());
                }
            }
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
    fn flush(&mut self) -> Result<()> {
        delivery::flush(
            &mut self.owner.db,
            self.addr.clone(),
            |_| Ok(ownership::now()),
            &CancellationToken::new(),
        )
        .map_err(|err| {
            hyperidle_domain::log::error(
                "runner",
                "could not retry session reports",
                serde_json::json!({"error": ownership::format_pg_error(&err)}),
            );
            Error::Unavailable
        })
    }
    pub fn wakeup(&self) -> Arc<tokio::sync::Notify> {
        self.live.ready.clone()
    }
    /// Holds off idle sleep while a turn runs, if the person chose that on the Workspaces screen.
    pub fn keep_awake(&mut self) {
        #[cfg(target_os = "macos")]
        {
            // The app saves the choice beside the profiles. The first release kept its
            // profile in that folder itself, so spaces can sit one or two levels below.
            let wanted = !self.active.is_empty()
                && self
                    .root
                    .ancestors()
                    .skip(1)
                    .take(2)
                    .any(|dir| dir.join("keep-awake").symlink_metadata().is_ok());
            if !wanted {
                self.awake = None;
            } else if self.awake.is_none() {
                self.awake = crate::awake::Awake::hold();
            }
        }
    }
    pub fn idle_wait(&mut self) -> Result<Duration> {
        let wait = Duration::from_secs(self.idle_seconds()?);
        // Even active runs and repeated control requests must respect the full look's deadline.
        Ok(match self.full_at {
            Some(at) => wait.min(FULL_LOOK.saturating_sub(at.elapsed())),
            None => wait,
        })
    }
    fn idle_seconds(&mut self) -> Result<u64> {
        if !self.active.is_empty() {
            return Ok(1);
        }
        let row = self.owner.db.query_one(
            "WITH due AS (
                SELECT coalesce(q.retry_after::timestamptz,now()) AS at
                FROM agent_session_requests q
                WHERE q.status='pending'
                UNION ALL
                SELECT claim_expires_at::timestamptz
                FROM agent_session_requests
                WHERE status='claimed'
                UNION ALL
                SELECT head.next_retry_at::timestamptz
                FROM (
                    SELECT DISTINCT ON (session_id) agent_id, next_retry_at
                    FROM pending_session_reports
                    ORDER BY session_id, sequence
                ) head
                JOIN agent_runner_keys k ON k.agent_id=head.agent_id
                WHERE k.moved_away=0 AND btrim(k.agent_key)<>''
            )
            SELECT greatest(1,least(30,ceil(extract(epoch FROM min(at)-now()))))::bigint FROM due",
            &[],
        )?;
        let wait = row.try_get::<_, i64>(0)? as u64;
        let notice = self.pauses.next_network_notice(Instant::now());
        Ok(notice.map_or(wait, |left| wait.min(left.as_secs() + 1)))
    }
    fn sync_live(&mut self) -> Result<Vec<AgentRunnerKeyRow>> {
        let keys = load_held_agent_runner_keys(&mut self.owner.db)?;
        let rt = self.runtime.as_ref().expect("worker runtime active");
        self.live.sync(rt, self.addr.clone(), &self.person, &keys);
        Ok(keys)
    }
    pub fn control(&mut self, request: serde_json::Value) -> serde_json::Value {
        use serde_json::json;
        let Some(req) = request["reqId"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
        else {
            return json!({"type":"error"});
        };
        let error = json!({"type":"error","reqId":req});
        let Some(id) = request["agentId"].as_str().filter(|id| !id.is_empty()) else {
            return error;
        };
        let Some(kind) = request["type"].as_str() else {
            return error;
        };
        let is_folder = matches!(kind, "folder_list" | "folder_add" | "folder_remove");
        if !is_folder && !matches!(kind, "state" | "take") {
            return error;
        }
        if is_folder {
            let folders = |data| json!({"type":"folders","reqId":req,"data":data});
            let view = ownership::post(
                &ownership::client(),
                &self.addr,
                &self.person,
                "actions/open_user",
                json!({"id":id}),
            );
            // As the old app: nothing is listed, and a change says who was not found.
            let Some(user) = view
                .ok()
                .map(|mut v| v["user"].take())
                .filter(|u| u["id"] == id)
            else {
                return folders(match kind {
                    "folder_list" => json!([]),
                    _ => json!({"ok":false,"code":"AGENT_NOT_FOUND"}),
                });
            };
            let Ok(existing) =
                crate::spaces::existing_agent_root(&mut self.owner.db, &self.root, &user)
            else {
                return error;
            };
            return match crate::folders::execute_with(existing.as_deref(), &request, || {
                crate::spaces::agent_root(&mut self.owner.db, &self.root, &user)
                    .map_err(|_| io::Error::other("space"))
            }) {
                Ok(data) => folders(data),
                Err(_) => error,
            };
        }
        if self.owner.check().is_err() {
            let _ = self.sync_live();
            return error;
        }
        let state = || json!({"type":"state","reqId":req});
        if kind == "take" && self.owner.cancellation(id).is_none() {
            if self.owner.take(id).is_err() {
                let _ = self.sync_live();
                return error;
            }
            self.full_at = None;
            self.live.ready.notify_one();
        }
        if self.sync_live().is_err() {
            return error;
        }
        let Ok(moved) = hyperidle_storage::keys::load_moved_away_agent_ids(&mut self.owner.db)
        else {
            return error;
        };
        let mut reply = state();
        reply["held"] = self.owner.cancellation(id).is_some().into();
        reply["movedAway"] = moved.iter().any(|s| s == id).into();
        reply
    }

    pub fn tick(&mut self) -> Result<()> {
        self.tick_at(Instant::now())
    }

    fn tick_at(&mut self, now: Instant) -> Result<()> {
        // Before anything that fails while the server is away.
        for scope in self.pauses.network_due(now) {
            self.paused(if scope.starts_with("network:provider:") {
                "The AI provider is unreachable. Agent runs are paused and will resume when the provider is restored."
            } else {
                "The server is unreachable. Agent runs are paused and will resume when the connection is restored."
            });
        }
        let looked = self.look(now);
        // A look that failed as a whole is made again in full.
        if looked.is_err() {
            self.full_at = None;
        }
        looked?.map_or(Ok(()), Err)
    }

    /// Looks at what is due. Gives back the failure of one agent's inbox pass.
    fn look(&mut self, now: Instant) -> Result<Option<Error>> {
        let due = std::mem::take(&mut *self.live.due.lock().unwrap());
        let full = due.all
            || self
                .full_at
                .is_none_or(|at| now.saturating_duration_since(at) >= FULL_LOOK);
        // The agents to look at, or `None` for all.
        let only = if full {
            self.full_at = Some(now);
            None
        } else {
            let mut agents = due.agents;
            agents.extend(self.active.iter().map(|a| a.lease.agent.clone()));
            // No run starts on a key, or past a stop, that this look did not ask about.
            for row in self.owner.db.query(
                "SELECT DISTINCT agent_id FROM agent_session_requests
                 WHERE status IN ('pending','claimed')",
                &[],
            )? {
                agents.insert(row.try_get(0)?);
            }
            Some(agents)
        };
        if let Err(err) = self.owner.check_of(only.as_ref()) {
            hyperidle_domain::log::error(
                "agent-orchestration.runner",
                "runner sweep failed",
                serde_json::json!({"error": err.summary()}),
            );
            let _ = self.sync_live();
            let _ = self.collect(false, now);
            return Err(map_owner_error(err));
        }
        if full && let Err(err) = self.owner.discover() {
            if matches!(err, ownership::Error::Revoked) {
                self.saving.cancel();
                for active in &self.active {
                    active.cancel.cancel();
                }
                self.revoked = true;
                return Err(Error::Revoked);
            }
            hyperidle_domain::log::error(
                "agent-orchestration.runner",
                "runner sweep failed",
                serde_json::json!({"error": err.summary()}),
            );
            let _ = self.sync_live();
            let _ = self.collect(false, now);
            let _ = self.flush();
            return Err(map_owner_error(err));
        }
        let mut pickup_err: Option<Error> = None;
        let keys = self.sync_live()?;
        for key in keys
            .iter()
            .filter(|k| only.as_ref().is_none_or(|ids| ids.contains(&k.agent_id)))
        {
            self.inbox.live = self
                .active
                .iter()
                .filter(|a| !a.turn.is_finished())
                .map(Active::reach)
                .collect();
            let picked = inbox::pickup(
                &mut self.owner.db,
                self.addr.clone(),
                &key.agent_id,
                &ownership::now(),
                &mut self.inbox,
            );
            for (key, row) in std::mem::take(&mut self.inbox.gave_up) {
                let addr = self.addr.clone();
                self.post_notice(move || notices::gave_up(&addr, &key, &row));
            }
            // What this pass could not finish is looked at again next time.
            if std::mem::take(&mut self.inbox.left) || picked.is_err() {
                let mut due = self.live.due.lock().unwrap();
                due.agents.insert(key.agent_id.clone());
            }
            match picked {
                Ok(acted) => self.cleanup_due |= acted > 0,
                Err(ownership::Error::Storage(err)) => {
                    inbox_failed(&key.agent_id, &ownership::format_pg_error(&err));
                    let _ = self.collect(false, now);
                    return Err(err.into());
                }
                Err(ownership::Error::Refused | ownership::Error::Revoked) => {
                    if let Err(err) = self.owner.check() {
                        inbox_failed(&key.agent_id, &err.summary());
                        pickup_err.get_or_insert_with(|| map_owner_error(err));
                    }
                    let _ = self.sync_live();
                }
                Err(err) => {
                    inbox_failed(&key.agent_id, &err.summary());
                    pickup_err.get_or_insert(Error::Unavailable);
                }
            }
        }
        self.collect(false, now)?;
        self.drain(now)?;
        self.flush()?;
        let keys = if self.release_retired()? {
            self.sync_live()?
        } else {
            keys
        };
        self.start_cleanup(keys)?;
        Ok(pickup_err)
    }
    fn retire(&mut self) -> Result<()> {
        let at = ownership::now();
        let mut tx = self.owner.db.transaction()?;
        tx.execute(
            "UPDATE agent_runner_keys SET moved_away=1,updated_at=$1 WHERE moved_away=0",
            &[&at],
        )?;
        tx.execute(
            "UPDATE agent_session_requests SET status='cancelled',claim_token=NULL,
            claim_expires_at=NULL,claimed_by=NULL,claimed_at=NULL,updated_at=$1
            WHERE status IN ('pending','claimed')",
            &[&at],
        )?;
        // Keep final reports. Replaying a stale start after reclaim would reopen finished work.
        tx.batch_execute("DELETE FROM pending_session_reports p
            WHERE p.payload_json::jsonb->>'state' IN ('queued','running')
              AND EXISTS (SELECT FROM pending_session_reports newer
                  WHERE newer.session_id=p.session_id AND newer.sequence>p.sequence);
            UPDATE pending_session_reports SET report_id=gen_random_uuid(),
                payload_json=(payload_json::jsonb || jsonb_build_object('state','ended','outcome','stopped'))::text
            WHERE payload_json::jsonb->>'state' IN ('queued','running')")?;
        tx.commit()?;
        Ok(())
    }

    pub fn shutdown(mut self) -> Result<()> {
        if let Some(rt) = self.runtime.as_ref() {
            self.live.stop(rt);
        }
        let mut first_err: Option<Error> = None;
        // A turn that already ended keeps its own result.
        let now = Instant::now();
        if let Err(err) = self.collect(false, now) {
            first_err.get_or_insert(err);
        }
        let at = ownership::now();
        for a in &self.active {
            if !a.cancel.is_cancelled()
                && let Err(err) = self.owner.db.execute(
                    "UPDATE agent_session_requests
                     SET termination_reason='shutdown',termination_requested_at=$2,updated_at=$2
                     WHERE id=$1 AND status='running' AND termination_reason IS NULL",
                    &[&a.lease.id, &at],
                )
            {
                first_err.get_or_insert(err.into());
            }
        }
        self.quitting.cancel();
        for a in &self.active {
            a.cancel.cancel();
        }
        if let Err(err) = self.collect(true, now) {
            first_err.get_or_insert(err);
        }
        self.cleanup_cancel.cancel();
        self.finish_cleanup();
        self.finish_notices();
        if let Err(err) = if self.revoked {
            self.retire()
        } else {
            self.flush()
        } {
            first_err.get_or_insert(err);
        }
        match first_err {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;
#[cfg(test)]
mod tests;
