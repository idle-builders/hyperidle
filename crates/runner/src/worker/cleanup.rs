//! A finished task's worktrees and empty branches go.
use crate::{Server, mounts, ownership};
use hyperidle_storage::keys::AgentRunnerKeyRow;
use serde_json::json;
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
    sync::PoisonError,
};
use tokio::runtime::Handle;
use tokio_postgres::Client;
use tokio_util::sync::CancellationToken;

/// Looks through every held agent's task folders. Runs on a blocking thread.
pub(super) fn run(
    db: &Client,
    addr: &Server,
    keys: &[AgentRunnerKeyRow],
    cancel: &CancellationToken,
) {
    let http = ownership::client();
    let mut seen = HashSet::<PathBuf>::new();
    for key in keys {
        if cancel.is_cancelled() {
            return;
        }
        let space: Option<String> = match Handle::current().block_on(db.query_opt(
            "SELECT space_path FROM agent_run_config WHERE agent_user_id=$1",
            &[&key.agent_id],
        )) {
            Ok(row) => row.and_then(|r| r.get(0)),
            Err(e) => {
                return hyperidle_domain::log::warn(
                    "agent-orchestration.runner",
                    "cleanupFinishedTaskWorktrees failed",
                    serde_json::json!({"error": ownership::format_pg_error(&e)}),
                );
            }
        };
        let Some(space) = space.filter(|s| !s.is_empty()) else {
            continue;
        };
        let space = Path::new(&space);
        for entry in fs::read_dir(space.join("tasks"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if cancel.is_cancelled() {
                return;
            }
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let folder = entry.path();
            if seen.contains(&folder) || mounts::worktrees(&folder).is_empty() {
                continue;
            }
            let id = entry.file_name().to_string_lossy().into_owned();
            let view = match ownership::post(
                &http,
                addr,
                &key.agent_key,
                "actions/open_task",
                json!({"id":id}),
            ) {
                Ok(view) => view,
                Err(ownership::Error::Unavailable) => return,
                Err(
                    ownership::Error::Refused
                    | ownership::Error::Revoked
                    | ownership::Error::Invalid,
                ) => break,
                Err(ownership::Error::Missing | ownership::Error::Storage(_)) => continue,
            };
            seen.insert(folder.clone());
            if view["task"]["id"] != id.as_str()
                || !matches!(view["task"]["state"].as_str(), Some("done" | "killed"))
            {
                continue;
            }
            // Held from the check to the removal: a run that starts meanwhile is either seen here
            // or waits to attach its folders.
            let lock = mounts::queue(&folder);
            let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
            if cancel.is_cancelled() {
                return;
            }
            let worktrees = mounts::worktrees(&folder);
            if worktrees.is_empty() {
                continue;
            }
            let folder_str = folder.to_string_lossy();
            // A run can mark the task done before it finishes using its checkout, and a
            // helper in the task's thread can still work in the owner's copy via a link.
            let busy = Handle::current().block_on(db.query_one(
                "SELECT EXISTS(
                     SELECT FROM sessions
                     WHERE state='active' AND (task_id=$1 OR sandbox_snapshot=$2)
                 ) OR EXISTS(
                     SELECT FROM agent_session_requests
                     WHERE (
                         stream_id='task:'||$1
                         OR task_id=$1
                         OR (pg_input_is_valid(payload_json,'jsonb')
                             AND payload_json::jsonb->'shareRepoOf'->>'taskId'=$1)
                     )
                     AND (status='running' OR status IN ('pending','claimed')
                          AND (retry_after IS NULL
                               OR NOT pg_input_is_valid(retry_after,'timestamptz')
                               OR retry_after::timestamptz<=now()))
                 )",
                &[&id, &folder_str.as_ref()],
            ));
            if !busy.is_ok_and(|row| !row.get::<_, bool>(0)) {
                continue;
            }
            let own = mounts::work_branch(space, &folder);
            for worktree in worktrees {
                if cancel.is_cancelled() {
                    return;
                }
                if let Err(error) = mounts::remove_worktree(&worktree, &own) {
                    hyperidle_domain::log::warn(
                        "agent-orchestration.runner",
                        "cleanupFinishedTaskWorktrees: cleanup for task failed",
                        serde_json::json!({"taskId": id, "error": error.to_string()}),
                    );
                }
            }
        }
    }
}
