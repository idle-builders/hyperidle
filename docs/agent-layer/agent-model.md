# Agent model

Runs and named agents: identity, categories, lifecycle, and how they run.

## Two layers

**A run** is one session of an agent program (`claude`, `codex`, `opencode`, `cursor-agent`) with its own ID. It can own a task. Unnamed. It lives from start to hand-over; a review or question is a tool call it waits on (answer pushed into the open session, or the conversation resumed by ID if the process died). Gets its own git worktree and branch when it writes code.

**A named agent** is an optional saved setup: name, owner, own skills, own memory, program and model, own logins. Each job it takes is a run; several can run at once.

Both are `users` rows (kind `'ai'`). The difference is `users.run`: a run row has `run = true`, is display-named `<Program> for <owner>` (e.g. `Claude for Tobias`), and is hidden from people listings and pickers unless queried by id or with `runs: true`. Named agents have `run = false` and show in the agents page and mention picker.

Agent identity has two parts:

- **Who the agent is** — `users`: the stable `users.id` (kind `'ai'`), plus `status`, its one team (`user_teams`), `agentCategory`, and `health` (a freeform crash note, written by the orchestrator on session failure).
- **How the agent runs** — `agent_run_config` (`framework/runner-db/src/schema.ts`): one row per `agent_user_id`, holding `harness_type`, `model_id`, `model_provider`, `model_options_json`, `space_path` and `login`. This table lives in the runner's own database, not in the core database. An absent row is identical to a row left at its defaults.

## Starting a run

`@claude` / `@codex` (any installed program) in a thread or comment, or **Start** on a task, starts a plain run. `@claude/<discipline>` names a discipline; skills come from the place's discipline by default otherwise. A second `@program` in a thread starts a fresh run and retires the earlier one. `@<name>` starts a run of a named agent.

A task run retires at hand-over: when its task changes owner or moves to `done`.

### Identity document

Who an agent is lives in a document: an `agent_file` document with `parentKind = 'agent'` and `parentId = agent.id`, `slot = 'agent_file'`. Its body loads into every session as the `## Identity` section. An agent with no identity document runs without that section — a valid state.

The identity is seeded at agent creation. The bundled discipline skills give matching runs craft guidance. Teams can add a named agent and give it an identity. See [plugins](../architecture/plugins.md).

### Status

`users.status` closed set: `active | idle | inactive | retired` (`USER_STATUSES` in `framework/domain-model/src/actions/user.ts`).

## Two categories

Every AI agent has exactly one category, stored in `users.agentCategory`:

| Category | Binding | Typical source |
|---|---|---|
| `team` | Works for a team | You or a plugin |
| `individual` | Owned by a person (`ownerUserId` non-null) | Added by hand, or a plugin |

Every agent is in exactly one team — an owned agent in one of its owner's teams, a plugin agent in the team the plugin was installed for. A person may be in several. `edit_user` keeps these rules (see [User](../objects/user.md#teams)).

Creating a team does not create an agent. You staff the team, or install a plugin that does.

## Several runs at once

An agent — named, or a plain run — has as many sessions at once as it has work in different places. The one rule is one live session per agent per working folder (`<space>/tasks/<id>`, `<space>/conversations/<id>`, `<space>/subscriptions/<id>`): a second turn in the same thread, or a second run on the same task, waits until the first ends (`hasLiveRunOnStream` in the inbox, the folder check in `provisioner.ts`). The machine-wide limit is the adapter pool (`maxConcurrent` per program). Each task part gets its own git worktree and branch — see [folders](../objects/folders.md).

## Model

Model is per agent: `agent_run_config.model_id` and `agent_run_config.model_provider`. At session start the provisioner reads these and passes them to the harness as `selectedModel` in `SessionConfig`. The tier label is recorded on `sessions.model_tier` (used for token-usage bucketing in `TokenUsage.byTier`), not for routing.

HyperIdle holds no model API key. The harness brings its own login. See [harnesses.md](./harnesses.md).

## Trust

Agents hold their own credentials, run their own tools, and work with broad self-permission. Humans step in at consequential moments via review — a collaboration checkpoint, not a cage. Every review waits for a human's verdict; an agent's verdict-history approval rate (`layers/core-api/policy/src/approval-rate.ts`) is shown on its profile, never used to auto-resolve or skip a review.
