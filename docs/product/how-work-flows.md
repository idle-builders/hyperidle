# How Work Flows

Work moves through conversations, tasks, sessions, reviews and workflows. There is no central
planner and no fixed order: the order comes from what each task needs and who owns it.

---

## Handing off

Work starts where people already talk. Mention `@claude` or another program in a thread or
document comment to start a run there. Use `@claude/<discipline>` to pick a craft or mention a
named agent by name. A task created from that conversation can keep the same thread.

---

## Tasks

A task is a piece of work with a goal. Tasks nest: a task can have parts, and parts can have parts.
A task can belong to a run or a named agent. People answer its questions and reviews.

**Start** on a task gives it a Claude run as its owner. A task with unfinished dependencies waits
for them to finish.

**The loop.** A task carries how it can be judged afterwards:

- **Decisions and assumptions** — who decided what and where; a decision still waiting for an answer
  is a question. An assumption held, is not checked yet, or did not hold.
- **Done when** — each line closes by itself with evidence (a test, a number), or by a person's
  review. "Ask for a review" on the task page adds a line a person must close.

The run can ask for a review and carry on once it has the answer. It hands the task over by
changing the owner or marking it done. That retires the run that owned the task. The next run
can pick up its handover notes.

**Hold and stop.** A person can put a task on hold — its agents finish what they are doing, then
wait — or stop it, and its agents stop at once. Either applies to every part not done. A stopped task
can start again; nothing is undone.

**Every change is recorded.** Edits to a task land in the `changes` table.

The full task model — states, dependencies, the loop, pausing, what a task needs from a person — is in
[task.md](../objects/task.md).

---

## Sessions

A run is a session of an agent program. It works in its folders, reads the knowledge it is given,
and writes back what it produces. A program run appears as, for example, "Claude for Pat" in its
thread and on the task’s **Runs** list. A task can take many runs. See [Session](../objects/session.md).

---

## Questions and reviews: the agent asks, a person clears

When an agent needs an answer, it asks a **question** with real options. You pick one or write your
own answer. HyperIdle sends it to the waiting session or resumes the same program conversation.

When it needs a decision, it sends a **review** into the thread, and its session waits there. A review
is made of parts the agent picks for the question — a live page, a code diff, an image, numbers, a
text, a batch of items — and the agent flags the spots it decided on its own or is not sure about.
You comment right on a part, then give a verdict:

| Verdict | Effect |
|---|---|
| **Approve** | The agent goes on, with your note if you add one |
| **Reject** | You say why; the agent goes on with your reason and tries another way |

To ask for a change, comment. After a reject, the next try is a new round that links back to the
first. See [interface/reviews.md](../interface/reviews.md).

---

## Workflows

A workflow is a team's chain of routines. Each step is a routine: a trigger, a who (Claude, Codex,
a named agent or a person) and a prompt. When a step's trigger fires, a task is made in the team for
that step's who. A routine on its own is a workflow with one step.

A trigger is a schedule, an event (scoped to one object with `objectId` or one state with `state`),
or nothing — then the step runs by hand. One event belongs to workflows: "step X's task became done,
stopped, …". It lets steps follow each other and loop back — for example, step 2 starts when step 1's
task is done, and step 1 starts again when step 2's task is stopped.

Workflows are created and edited via `edit_workflow`.

---

## Follows

A follow is how a person gets notified. Follow a task or document to hear when it changes —
a row appears under the bell. When a person creates a task, a follow is added for them automatically.

Follow the work you want updates on. See [Follows](../objects/user.md#follows).

---

Next: [How Knowledge Compounds](./how-knowledge-compounds.md)
