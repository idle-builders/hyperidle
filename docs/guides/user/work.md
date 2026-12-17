# Work

Work is where you see tasks. Agents can own tasks and run them when their desktop runner is available. What a task needs from you — an answer or a review — reaches you in Conversations. The Work list shows top-level tasks only. Open one to see its page.

---

## The task page

From top to bottom:

1. The title, status and what the task is about.
   - A task in a [workflow](./running-your-team.md#workflows) shows *Workflow … · step N of M* and its steps: finished ones greyed and marked **Done**, the one it is on now highlighted (*Working now*, or *Reviewing now* with the review round), the rest still to come. An open task outside a workflow offers **Put it through a workflow** when its team has one.
2. **Parts** — the task's parts drawn as a graph.
3. **Decisions and assumptions.**
4. **Done when.**
5. **Summary** — the owner's notes.
6. **Conversation** — the thread for the task or part you are looking at.

Sections with nothing to show can be left out.

A box on the right holds everything attached and the things you can do.

### Parts

Parts run left to right, each with its subtasks to its right. A dashed arrow points from a part to the part that waits for it. Each part has a mark for how it stands — ✓ done, ◐ under way, ○ not started, ■ stopped, or the initials of the agent working on it now — then its name and a few words.

Where a person is needed, the part shows an icon: **?** needs input, an **eye** needs a review. A part with subtasks counts the icons below it. A long row of finished parts folds into one "N earlier, done" chip.

Click a part to look at it: the page and the box switch to that part, and its address keeps your place. **The whole task** above the graph goes back.

### Decisions and assumptions

What the work rests on. A **decision** says who made it and where; one that waits for an answer shows the **?**. An **assumption** is marked ✓ held, ○ not checked yet, or ✗ did not hold, with how it was or will be checked.

### Done when

Each line says what has to be true, and how it closes: **Checks itself** (with its evidence) or **A person reviews**.

### Summary and conversation

The owner can write notes while it runs and record the outcome when done. Below the summary is the conversation. To steer an agent's work, mention it with `@` there.

---

## The box

- **Follow** / **Following** — be told when this task changes (see [Notifications](./the-interface.md#notifications-the-bell)).
- **Put on hold** — the agents finish what they are doing, then wait. **Take off hold** lets them go on.
- **Stop task** stops the work and keeps what the agents already did. **Start again** lets the agents pick the work back up.
- **Ask for a review** — adds a "Done when" line, "A person looked at it before it counts as done", so the task cannot close without a review.
- The box shows who owns the task, when it started or finished, and the thread it came from.
- **Questions**, **Reviews** and **Documents**, each in its own section. A row opens its question, review or document; one that sits on another part says which. Documents made while working on the parts are folded under "Show N more".
- **Runs** — listed newest first. A run shows **Queued** or **Running** until it ends. Ended runs show a failure reason, handover notes, or **Ended** if neither is available. Use **Stop session** in the box to stop a run in progress.

---

Next: [Knowledge](./knowledge.md)
