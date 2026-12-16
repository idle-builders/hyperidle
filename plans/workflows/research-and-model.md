# Workflows: what people build, what we have, the model (2026-12-16)

Draft for founder decisions. Sources are vendor docs; treat capability claims as claims.

## What we checked in the running app (2026-12-16, main @ 22614c13a)

Real server + runner + real Claude runs, demo world.

- A time trigger on a named agent (Growth, every minute) fired and started a run. Works.
- An event trigger on a named agent ("a task changes") started a run on every task change. Works,
  but with no filter it woke Growth 4 times in one minute, mostly to find nothing to do.
- An unnamed run (`Claude for Finn`) cannot hold a trigger: `edit_user` refuses with
  `agent_not_runnable` once the run retires. There is no "start a fresh @claude run on this
  trigger".
- Task chaining works: step 1 (unnamed Claude run) done → step 2 (Growth) left `hold` and ran →
  step 3 (unnamed Claude run) left `hold` and ran. About 50 seconds, no person. But it is one-off:
  each chain is built by hand, and a person cannot set "waits for" in the UI.
- Only a person may give a review verdict (`verdict_not_human`, `thread-actions.ts`). A
  "Codex reviews until it passes" step needs an agent verdict.

## What people build now

Almost every coding-agent product landed on **one trigger + one prompt + one agent run**:
GitHub Agentic Workflows (markdown file, compiled to Actions), Claude Code scheduled tasks, Codex
automations, Cursor automations, Linear agent automations, Devin, Factory. None has a real
multi-step chain; the build → review → fix loop happens because a review comment is itself a
trigger for a fix run. Explicit steps, branches and human gates live in general automation tools
(n8n, Relay, Lindy) and code frameworks (LangGraph, CrewAI). Visual agent canvases are not
winning; loops without a cap have burned money.

Workflows teams run most (L = loop, H = human gate):

1. Issue → agent PR → AI review → human review → merge (L, H)
2. AI review of every new PR (H)
3. Fix review comments / keep a PR green until it passes (L)
4. CI failure → diagnosis or fix PR (H)
5. Triage new issues: label, find duplicates, hand to an agent
6. Chat bug report → fix PR (H)
7. Error tracker alert → investigate → fix PR (H)
8. Incident → investigate, post findings
9. Check after deploy → go / no-go (H)
10. Daily / weekly digest of work to a channel
11. Keep docs in step with code on every merge (H)
12. Long-running improver: one item a day, remembers across runs (L across days)
13. Dependency and security upgrades (H)

Deploy is almost always left to normal CI/CD, triggered by the merge.

Takeaways:

- The unit is **trigger + who + instruction**. A workflow is an ordered list of steps.
- A loop belongs to a pair of steps ("until the reviewer passes, at most N rounds"), not a graph.
- State between steps lives on the work item itself, so each next step is just an event on it.
- A human step is a step whose "who" is a person: approve or send back.
- Three triggers cover nearly everything: time, event with a simple filter, by hand.
- Memory across runs, a run history, auto-pause after repeated failures.
- Templates for the top few, and "describe it and I'll set it up".

## The model (proposed)

**A workflow** has a name, an owner (person or team), a trigger and a list of steps.

**Trigger** — one of:
- **By hand** — Run, or pick the workflow when starting a task.
- **Time** — a schedule.
- **Event** — one of the object events, with a simple filter (task reaches a state, in a team,
  under a task).

**Step** — who + instruction. Who is a program (`claude`, `codex`, …), a named agent, or a
person. A step either **works** or **reviews**. A review that passes moves on; one that sends
back returns to the work step before it, which carries on with the feedback. Capped at N rounds,
then a person decides.

**A workflow run is a task.** The task carries the work from step to step: its owner changes per
step, its thread holds the talk, its Runs list shows each step's run, reviews are the existing
reviews. Time and event triggers create the task; "by hand" uses the task you start.

Founder's example as one workflow:

| # | Who | Does |
|---|---|---|
| 1 | Claude | Builds the task |
| 2 | Codex | Reviews; back to 1 until it passes |
| 3 | A person | Reviews; back to 1 until approved |
| 4 | Deployer (named agent) | Delivers the merged changes |

Trigger: a task is started in team Product.

## What changes

1. **Rename** subscriptions → workflows everywhere (table, actions, UI, docs). A person's
   notification rules are not workflows and move apart.
2. **A program can be the "who"**: a step starts a fresh run of `claude` or `codex`, owned by the
   workflow's owner. No named agent needed.
3. **Event filters**, so an event trigger only fires when it matters.
4. **Steps**: a reaction on `task.changed` moves the task to the next step (new owner), or back.
5. **Agents may give a verdict** on a review step.
6. **UI**: a place to see and build workflows as a list of steps (not a canvas); the task page
   shows which step it is on.

Too big for one change. Phases, each shippable:

- A. Rename + program as "who" + event filters (today's routines, done right).
- B. Steps, review loops, agent verdicts.
- C. Builder UI and step strip on the task page; templates.

## Decisions (Q&A with founder)

1. **2026-12-16 — "Workflows", not "subscriptions".** Founder: "workflows is the better word".
2. **2026-12-16 — A program alone can run a workflow, on time or event.** Founder: "it should be
   possible to assign just Claude or codex to a routine/workflow time and event based."
3. **2026-12-16 — Reusable multi-step workflows with review loops**, built by people, ideally in
   the UI. Founder's example above.
4. **2026-12-16 — The model stands; a routine is a one-step workflow; each run is a task.**
   Founder: "Yeah the model makes sense. A routine is just a single step workflow."
5. **2026-12-16 — Simple, reuse, clean up; UI is a stack of steps, not a graph.** Founder: "Try
   to think simple. No new overengineeing. Simplicity wins. Reuse and adapt what exists. Cleanup
   wins over parallel engineering." and "rather a table / stack of steps with possible loop back
   or skip connection indication. We are not building a full blown n8n".

Tracked as idle task T-v3dhsn.
