# Agent model

How runs and named agents get work, use knowledge, and report back.

## Runs and named agents

**A run** is a session of an agent program: `claude`, `codex`, `opencode`, or `cursor-agent`. A run started directly with a program gets its own user ID and can own a task.

**A named agent** is an optional saved setup with its own name, skills, memory, program, model, and login settings. Its jobs are runs under its saved user ID. Several can run at once.

Both identities use `users` rows with `kind = 'ai'`. A program run has `run = true` and records its choice in `program`. Its display name uses the owner's first name, as in `Claude for Tobias`. Without an owner it uses the team name, falling back to `Team`. Runs appear in the thread and on the task's **Runs** list. People listings hide them by default. Look up a run by ID or pass `runs: true` to include runs in a search. Named agents have `run = false` and appear in people listings and the mention picker.

Agent identity has two parts:

- **Who the agent is** — `users`: the stable `users.id` (kind `'ai'`), plus `status`, its one team (`user_teams`), `agentCategory`, and `health` (a freeform crash note, written by the orchestrator on session failure).
- **How the agent runs** — `agent_run_config` (`framework/runner-db/src/schema.ts`): one row per `agent_user_id`, holding `harness_type`, `model_id`, `model_provider`, `model_options_json`, `space_path` and `login`. This table lives in the runner's own database, not in the core database. An absent row is identical to a row left at its defaults.

## Starting a run

Mention a program such as `@claude` or `@codex` in a thread or comment to start a run there. `@claude/<discipline>` picks a discipline. A run can also take its discipline from the named agent hosting the thread or from the source document. Mention the same program again to start a fresh run and retire the earlier active run of that program for the same owner in that thread. Use `@<name>` to reach a named agent.

**Start** on a task creates a Claude run that owns the task. An `edit_task` call with `startRun: true` can pick another `program`. A task run returns with `edit_task` by changing the owner or marking its task `done`. Either action retires the run that owned the task. Reviews and questionnaires leave it waiting for an answer. See [Return gate](./return-gate.md).

On first start the conversation opens with `@claude ` ready to send. Named agents are added by hand or through plugins. The bundled `discipline-skills` plugin adds skill documents and uses their `discipline:` frontmatter to match them to runs.

### Identity document

Who an agent is lives in a document: an `agent_file` document with `parentKind = 'agent'` and `parentId = agent.id`, `slot = 'agent_file'`. Its body loads into every session as the `## Identity` section. An agent with no identity document runs without that section — a valid state.

A team can give a named agent an identity document. See [Plugins](../architecture/plugins.md).

### Memory

Task sessions load the About documents of the agent's owner and the people in the task thread when those documents exist. A program run in a conversation loads the sender's About document. Edits sync back to the person's About document. Named agents keep their own memory. When a program run saves a learning as memory, it goes to the team by default or to the named discipline if the write specifies one. See [Documents in sessions](../objects/documents-in-sessions.md).

### Status

`users.status` closed set: `active | idle | inactive | retired` (`USER_STATUSES` in `framework/domain-model/src/actions/user.ts`).

## Two categories

Every AI agent has exactly one category, stored in `users.agentCategory`:

| Category | Binding | Typical source |
|---|---|---|
| `team` | Works for a team | You or a plugin |
| `individual` | Owned by a person (`ownerUserId` non-null) | Added by hand, or a plugin |

An owned agent works in one of its owner’s teams. A plugin agent can work for one team or for everyone. A person may be in several teams. See [User](../objects/user.md#teams).

Creating a team does not create an agent. You staff the team, or install a plugin that does.

## Several runs at once

A named agent can work in several places at once, with one live session per agent per working folder. When an agent mounts a linked Git repository, each task part has its own worktree and branch at `agent/<space>/tasks/<partId>`. The next run in the same space and task part picks up that branch. A task run reads the latest handover notes from the server, even when the previous run used another runner. See [Folders](../objects/folders.md) and [Session](../objects/session.md).

## Model

The provisioner passes `agent_run_config.model_id` to the harness as `SessionConfig.selectedModel` when a model is set. The runner records the session’s tier in `sessions.model_tier` for reporting token use.

HyperIdle holds no model API key. The harness brings its own login. See [harnesses.md](./harnesses.md).

## Trust

Agents hold their own credentials, run their own tools, and work with broad self-permission. Humans step in at consequential moments via review — a collaboration checkpoint, not a cage. A person gives the verdict on each review.
