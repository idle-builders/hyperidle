# What an agent is: landscape and gap (T-cg46wr, 2026-12-06)

Second pass after `agent-patterns-research.md`. Widens from coding to work-tool
agents and personal agents, then sets HyperIdle's code against it. Sources are
mostly vendor docs; treat capability claims as claims.

## The split everyone is landing on

Two things that used to be one "agent":

- **The run** — short, unnamed, one task, own sandbox, gone when it hands over.
  Copilot (one issue → one PR), Codex cloud tasks, Cursor cloud agents, Stripe
  Minions, Devin sessions, Gemini Tasks, Claude Tag's per-thread sandbox.
- **The standing agent** — lasting, named, has rights, memory and someone who
  answers for it. Linear agent "app users" (human stays assignee, agent is
  *delegate*), Asana AI Teammates (memory shown on profile), Notion Custom
  Agents, Microsoft Entra Agent ID (agent has a manager/sponsor), Claude Tag
  (one Claude per Slack workspace), Grok Bot "chief of staff", OpenClaw.

What fills the run is **files**, not a persona: AGENTS.md, skills (SKILL.md,
now an open format), playbooks, repo memory.

## Patterns

1. **Coordinator + throwaway workers.** OpenClaw main session spawns background
   sub-agents (cap 5, archive after 60 min, `/subagents steer|kill`); Grok Bot
   chief of staff over specialist bots; Devin coordinator starts child sessions
   with spend caps; Slackbot routes to specialist agents. Workers rarely talk to
   each other; results come back through the lead, in its voice.
2. **Start from events, show on the work item.** Assign, @mention, schedule,
   webhook. Progress lives on the issue/thread (Linear AgentSession, Copilot
   session log, Claude Tag live checklist).
3. **Memory follows places in shared settings.** Personal memory never enters
   groups (ChatGPT, Meta, OpenClaw). Team memory belongs to the channel/project
   (Claude Tag per channel, Claude project memory). Memory is visible and
   editable everywhere.
4. **Team bot vs personal bot is split by attribution.** Team bot: own accounts,
   shared memory, anyone in the channel can steer. Personal bot reached from a
   group: your accounts, your private memory, "on behalf of @x".
5. **Proactive is standard.** Schedules, heartbeats, morning briefs, watches.
6. **A human stays answerable.** Linear assignee, Microsoft sponsor, Stripe
   review on every PR.
7. **Roles survive as named templates, not identities.** Copilot custom agents,
   Factory droids, Claude subagents are files you load; some now keep memory.

Counter-evidence to "agents are going away": enterprise is adding agent
identity (Entra, Google agent registry), and work tools show agents as named
members. The name moved to the standing agent; the run lost it.

## HyperIdle today (code, not docs)

- Every agent is a lasting named `users` row (`kind='ai'`). Nothing creates a
  per-task agent; a session needs an agent id.
- Runs: one session at a time per agent (`max_concurrent_sessions` default 1,
  nothing sets it — `framework/runner-db/src/schema.ts:135`).
- Skills exist (documents in a `skill` slot, per install/team/agent, filtered by
  discipline) and are written into the run. Personas still exist: first start
  makes "Builder" (`layers/core-api/src/routes/start.ts:29`), role-personas ships
  seven.
- No coordinator. No agent spawns a run; harnesses report `subAgents: false`
  (`cli-harness-adapter.ts:1080`). Hand-on is only @mention or re-owning a task.
- Memory: agent-scoped documents + team knowledge + task notes. Task handover
  notes are read from the runner's local DB; the server copy is never read, so
  a task moving runners loses them.
- Docs drift: docs say every person gets a personal assistant with nine
  subscriptions; code gives only the first person "Builder", no subscriptions,
  and later joiners nothing.

## Gap

| Pattern out there | HyperIdle |
|---|---|
| Run with no name, born from a task | A run owns its task with no named agent (runs share their owner's space) |
| Many runs in parallel | Several runs at once, per agent too; one live session per agent per working folder |
| Coordinator spawns + steers workers | None; only hand-off by owner change |
| Role = skills loaded per run | Role = named agent with discipline + identity doc |
| Personal agent per person, can act for you | Only first person gets one; nobody after |
| Team bot anyone in a thread can steer | @mention works; no "team's own agent" concept |
| Handover in files that travel with the work | Task record exists (our edge); handover notes are read from the server, so they follow the task to any runner |
| Memory per place, personal kept out of groups | Memory per agent / team / install; no rule for personal vs shared |
| Human answerable for each agent | Owner exists for `individual`; `team` agents have no one |

## What HyperIdle already has that others lack

The task record (goal, done-when, decisions, assumptions, reviews) and team
knowledge are exactly the "files that travel" the run model needs. Most
products bolt this on; here it is the core.

## Decisions (Q&A with founder)

1. **2026-12-07 — Runs and agents are layers; use them as you like.** A run
   works with nothing named at all. A named agent is optional on top — one
   coordinator, or several personalised agents (like Grok Bot or OpenAI). No
   forced shape. Founder: "runs and agents are just layers and you use them as
   you like."
2. **2026-12-07 — Skills and memory stack in layers.** Place-based (team,
   project, repo, thread) or discipline-based (portable across repos), plus a
   named agent's own skills and memory as a further personal layer.
3. **2026-12-07 — Owner (person or team) is a separate axis from named or
   not, and it decides where the work runs.** A personal agent, or a run you
   requested, runs on your machine. A team agent, or a team run, runs on the
   shared runner — and a local computer can act as that shared runner. So:
   person × team, crossed with named agent × plain run.
4. **2026-12-07 — Spawning goes through the task tree.** Starting another
   session always needs a task: the coordinator adds a part, a fresh run takes
   it and reports back through the record. Helpers the agent program spawns
   inside its own run (e.g. Claude Code subagents) stay inside that run;
   HyperIdle doesn't model them.
5. **2026-12-07 — A run has its own ID and can own a task.** Not named, but
   addressable: a task's owner is a named agent or a run.

6. **2026-12-07 — A run is one session, and a review does not end it.** A
   review or question is a tool call; the run keeps its ID and waits. The
   answer is pushed into the open session; if the process died, the same
   conversation is resumed by ID. One run owns its task until hand-over.

7. **2026-12-07 — Starting a plain run: @ the program, discipline optional.**
   `@claude` / `@codex` in a thread or comment, or Start on a task, starts a
   fresh run. Skills come from the place (task/team discipline) by default;
   naming a discipline overrides. Named agents keep their own `@name`.

8. **2026-12-07 — Memory: runs write to shared memory; named agents may keep
   their own; each person has a memory about how to work with them.** A run's
   learnings go to shared memory (place or discipline). A named agent can also
   have its own. A person-specific memory helps any agent work with that
   person.

9. **2026-12-07 — Person memory loads wherever an agent works with that
   person** (runs they start, threads they're in, reviews/questions to them),
   team runs included. Truly private notes belong in a named personal agent's
   own memory, which stays out of team work.

10. **2026-12-07 — A named agent is a saved setup; its jobs are runs.** Lasts:
    name, owner (person or team → where it runs), own skills, own memory,
    program and model, own logins. Each job is a run of that agent; several
    at once. Coordinating is not a type: any named agent or plain run
    coordinates by adding parts to a task.

11. **2026-12-07 — Every run that writes code gets its own worktree and
    branch.** No shared writable folder; collisions surface as merge conflicts
    on the run's pull request.

12. **2026-12-07 — Fresh install starts with nothing named.** No "Builder";
    the first conversation uses `@claude`. role-personas becomes discipline
    skill packs, not agents. Named agents are added when wanted.

## The model (draft for founder sign-off)

**Two layers, both optional on top of the first.**

- **Run** — the unit of work. One session of an agent program (`claude`,
  `codex`, …) with its own ID. Can own a task. Unnamed. Lives from start to
  hand-over; a review or question is a tool call it waits on (answer pushed
  into the open session, or the conversation resumed by ID if the process
  died). Gets its own worktree and branch when it writes code. Gone after
  hand-over; what it learned is in shared memory and the task record.
- **Named agent** — optional saved setup: name, owner, own skills, own memory,
  program and model, own logins. Each job it takes is a run of that agent;
  several at once. A person can have none, one, or many.

**Owner** — every run and named agent belongs to a person or a team. Owner
decides where it runs: a person's on their machine, a team's on the shared
runner — which can be any local computer acting as it.

**Starting** — `@claude` / `@codex` in a thread or comment, or Start on a task,
starts a plain run. `@<name>` starts a run of a named agent.

**Coordinating** — not a type. Any run or named agent coordinates by adding
parts to a task; each part is taken by a fresh run that reports back through
the record. Starting another session always needs a task. Helpers inside one
run (the program's own subagents) are not modelled.

**Skills and memory stack per run:**

| Layer | Skills | Memory | Loads when |
|---|---|---|---|
| Place (team, project, repo, thread) | yes | shared, runs write here | run works there |
| Discipline (portable across repos) | yes | shared, runs write here | task/team discipline, or named |
| Person | — | how to work with this person | agent works with that person, team runs included |
| Named agent | own | own, private to it | run of that agent |

**Fresh install** — nothing named. First conversation uses `@claude`.
role-personas becomes discipline skill packs.

## What changes in the product

- **Tasks:** owner may be a run (today: a user row). "A person is never
  assigned a task" stays.
- **Sessions → runs:** a run gets a public ID, owns its task, survives
  reviews; review/question become wait-in-run tool calls instead of ending
  the session; return gate re-shaped around hand-over.
- **Runner:** many runs per named agent; runs without an agent; one worktree +
  branch per writing run; handover notes read from the server, not the
  runner's local DB.
- **Shared team runner:** no change. A local computer can act as the team's
  shared runner (founder, 2026-12-07).
- **Agents page (People.tsx):** lists named agents only (may be empty); runs
  shown on tasks and threads, not as people.
- **Memory:** person memory layer (new); discipline layer for memory, not only
  skills; run learnings written to place/discipline.
- **Mentions:** `@claude` / `@codex` start plain runs.
- **First start:** no "Builder"; role-personas → discipline skill packs.
- **Docs:** agent-model.md, what-is-hyperidle.md, how-work-flows.md,
  return-gate.md rewritten to this model.
- **T-99rh7g (runner settings from any window):** logins and program/model
  belong to the owner (person or team) or the named agent, not to "the agent"
  by default; re-scope to that.

## Can a run stay alive through a review? (checked 2026-12-07)

- One blocking tool call: no. Cursor ~60s fixed, Codex 60s default, OpenCode
  12h, Claude Code ~28h wall + 5-min idle on HTTP.
- An agent keeping itself waiting: partly. Claude Code background commands
  (max 2h unless raised by env), Monitor (max 30m), `/loop` + ScheduleWakeup
  (1m–1h per wakeup, up to 30 days, but not with stream-json input). Each
  wakeup is a full model turn; hourly gaps miss the prompt cache. Fine for
  minutes–hours, wasteful for days.
- Pushing the answer into a live session: yes, intended. Claude stream-json
  stdin / Agent SDK, Codex app-server `turn/start` on the thread, OpenCode
  serve `POST /session/{id}/prompt`. HyperIdle already runs claude, codex and
  opencode in these modes.
- Resume by ID when the process is gone: works in all four; HyperIdle already
  does it for review verdicts (`provisioner.ts:1669`).
- So "same session" = same conversation ID; the process may or may not live.
  Sources: code.claude.com/docs/en/headless, /scheduled-tasks, /tools-reference;
  learn.chatgpt.com/docs/app-server; opencode.ai/docs/server.
