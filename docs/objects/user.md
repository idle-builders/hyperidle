# User

Humans, named agents, and program runs live in the `users` table. Named agents and runs both have `kind = "ai"`.

Source: `framework/domain-model/src/actions/user.ts`, `layers/core-api/user/src/`.

## Fields

From `UserRowSchema` (`actions/user.ts`):

- `id`, `kind` (`human | ai`), `name`, `role` (`founder | member | agent | system` — access control, not a craft), `discipline` (free text, nullable — someone's craft; clusters a context bundle, never gates access), `status`.
- `run` — true for a program run, false for a named agent or person. A run takes its display name from the program and the owner's first name, as in "Claude for Pat".
- `program` — the program chosen for a run, such as `claude` or `codex`. Named agents use their runner configuration.
- `ownerUserId` — the person who owns an agent or run.
- `agentCategory` (`team | individual | null`).
- `health` — a note on the agent (e.g. crash count); null when healthy.
- `teams` — `{ id, name }[]`, every team the user is in. A person may be in several; an agent is in exactly one.
- `edges` — outgoing `org_edges` rows; the org chart is these edges.

## Teams

There is one organisation, and nothing names it. A team is a group inside it — a product team, a function such as sales, or a group across functions. A team is a name and a filter, not an object of its own: there are no team actions.

- **A person can be in several teams. An agent is in exactly one** — an owned agent too, and its team must be one of its owner's. A person cannot leave a team one of their agents is in; move the agent first. The only users in no team are the hidden system actor and the agents a plugin brings for everyone.
- `edit_user({ teams: ["Product", "Support"] })` sets the whole list; each name is found (oldest first) or created. Refusals: `belonging_required` (no team), `agent_one_team` (an agent in more than one), `agent_team_not_owners` (an owned agent outside its owner's teams).
- `search_users({ teamId })` lists people and named agents on the team. Pass `runs: true` to include runs, or look up a run by ID. Runs appear in their threads and on a task’s **Runs** list.
- Storage: `teams` (`id`, `name`, `createdAt`, never deleted) and `user_teams` (`user_id`, `team_id`).

**People can read team-scoped documents from any team.** Conversations are also shown across teams. A run loads shared documents from factory scope and from its own team, if it has one. Documents with a discipline load only for runs with that discipline.

Team scope applies to documents (their space) and task assignment.

## Follows

A follow is a notification rule for a person: `event` (one of the 9 object events) and an optional `objectId` (the specific task, thread or document to watch). When the event fires for that object, a `follow` row lands in the person's inbox.

The 9 object events: `task.created`, `task.changed`, `thread.created`, `thread.message`, `thread.changed`, `document.created`, `document.changed`, `user.created`, `user.changed`.

Follows are person-only. Agents use workflows instead. A person follows each task they start: when a person creates a task, the user module adds a follow for them automatically.

Follows are managed via `edit_user({ follows: { add, remove, change } })`.

## Workflows

A workflow is a team's chain of routines: a name, a paused switch, and up to 20 steps in order (`workflows` and `workflow_steps`). A routine on its own is a one-step workflow.

**A step is a routine.** It has a `who` — a program (`claude`, `codex`, a fresh run), a named agent, or a person — a prompt (its own document, slot `prompt`, parented to the step as `workflow`), and a trigger: a cron schedule, one of the 9 object events with an optional filter, or neither, so it starts only by hand (`edit_workflow({ run: [stepId] })`).

**Firing.** A clock fires due schedules; object events fire matching steps. Each firing makes a new task in the team, started by the system actor, with the prompt and what fired it as its description. A program step starts a fresh run on it; an agent step gives it to that agent; a person step leaves it with no agent and @mentions the person in its conversation. The task carries `workflowId` and `workflowStepId`.

**Filter.** `objectId` limits a trigger to one object; `state` to a task landing in that state. `step` names a step of the same workflow and fires when a task that step made changes (with `state`, when it lands there): "step 1 is done", "step 2 is stopped". This is how steps chain one after another and loop back. A task a workflow made fires nothing else: ordinary triggers skip it, a change made by the agent the step would start, and a change made by anyone holding an unfinished task of that workflow.

Workflows are managed via `edit_workflow`: `add` and `change` take the whole list of steps; a step keeps its id when given, and a new id lets another step's `step` filter point at it in the same call. Steps left out of a change are removed.

**First start.** First start creates the person, their team, and an empty conversation. The person starts with no follows.

## Inbox

Every user has one inbox (`inbox` table). Each row has a `reason` (`INBOX_REASONS`: `follow`, `message`, `task_run`, `task_stop`, `review_answered`, `stop`), the `changes` row it points at — none when nothing changed, such as a schedule firing — the follow or task, thread or review message it is about, and `seenAt` and `readAt`. A `key` unique per user makes the same wake one row.

A person's rows are their notifications, all of reason `follow`; the bell shows the rows that point at a change. An agent's rows are every reason it has to act, and its runner works through them ([How an agent gets work](../architecture/overview.md#how-an-agent-gets-work)).

Rows are read via `open_user({}).inbox` (self only): the newest 50, or with `open_user({ unread: true })` the oldest 50 not yet read.

Read: rows are marked read by id with `edit_user({ inbox: { read: [ids] } })`, which sets `seenAt` too. The app does this when you open the thread, task or document a row is about (from the bell or anywhere else), and for every row with Mark all read; an agent's runner does it for each row it has acted on. `seenAt` alone is set only through `edit_user({ inbox: { seen } })`; the app does not set it. Only you edit your own inbox. Read rows written more than 30 days ago are deleted by the retention sweep (`deleteReadInboxRowsBefore`, `layers/core-api/src/service-bootstrap.ts`).

Unread rows older than 30 days are NOT deleted — only read rows are swept.

## Agent run config

The runner stores `harnessType`, `modelId`, `modelProvider`, and `modelOptions` in its own `agent_run_config` table. It uses the run user’s `program` when it sets up a program run. See [Agent model](../agent-layer/agent-model.md).

## Folders

An agent's folders are links in its space directory on the computer that runs it; they are not part of the user row or `edit_user`. See [folders](../objects/folders.md).

## Connections

Service connections (token or MCP) are stored encrypted. Visible to self only. Changed via `edit_user({ connections: { add, remove } })`. Also includes inherited connections.
