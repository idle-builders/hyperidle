# Running your team

A team is a group inside your organisation: a product team, a function such as sales, or a group across functions. The first team you create when you start is the company's global team — everyone joins it automatically. A person can be in several teams; an agent is in one. Conversations are across all teams. In Knowledge each team is a space, and Work can show one team's tasks.

---

## The team page

In the sidebar, open **Work**, pick a team in the team switch, then press **The team ›**.

The page lists the team's people, each with the agents that work for them, then the agents that work for the whole team. Each row says what that person or agent is doing now; click it to open their [page](./agents.md).

When the team has a default runner, the box on the right shows **Runs its agents** and the person whose Mac picks up the team's shared agents by default. Any member can change it from the same box.

**Add someone to …** [adds an agent](./agents.md#adding-an-agent). People can [join a shared workspace](./getting-started.md#join-a-shared-workspace) from their Mac.

The box on the right holds the team's **plugins**.

---

## Workflows

A workflow is a few routines in a row. Each step is one routine: what starts it, who does it (Claude, Codex, one of the team's agents, or one of its people), and what it is told. A routine on its own is a workflow with one step.

The team page lists the team's workflows: each row shows who does the steps, in order, and what starts it. **Add a workflow** makes one with a single Claude step; **or start from an example** offers *Ship a change* (Claude builds, Codex checks and sends it back to Claude by stopping its task, you look at the result), *Upgrade dependencies every Monday* and *Codex checks Claude*.

On a workflow's page each step is a row: what starts it on a quiet line on top, then its number, who and what it is told. Click the name to rename it. Click a step to change it, or **Add a step**. A step starts:

- **By hand** — open it and press **Run it now**.
- **After a step** — when another step's task is done, stopped, in review, blocked or under way. This is how steps follow each other, and how one goes back to an earlier step.
- **At a time** — every day, week or on the first day of each month. Times are in UTC.
- **When something happens** in the team — a task, thread, document or person changing.

Each time a step starts it makes a task for its who; a person gets a mention in that task's conversation. When a step's task starts an earlier step again, the end of its row says so: "↺ Back to 1 when stopped". **Pause it** stops the whole workflow from starting on its own; **Remove this workflow** deletes it.

A task a workflow made says which step of which workflow it is, with a link to the workflow. How triggers chain: [Workflows](../../objects/user.md#workflows).

---

## Plugins

A plugin is a ready-made pack of agents, skills, reasons to start, and services. What it adds are ordinary agents and documents, yours to change. Plugins live in the team page's box; there is no store.

The list shows the plugins installed for the team, and the ones that come with HyperIdle ("Comes with HyperIdle · not installed"). Click one to open its page.

**Add a plugin** brings one from elsewhere: **From** a git address, a folder or a zip file, **Where** it is, and **For** this team.

### A plugin's page

The page lists agents, skills, reasons to start and services. Agents cannot use the listed services through the plugin. Once installed, you can open each agent's page. The box has:

- **Install** — for one that comes with the app and is not installed yet.
- **Switch off** / **Switch on** — off pauses its agents and their reasons to start.
- **Remove** — takes its agents out of the team and archives its documents. The team page then offers **Undo**.
- Its version, where it came from, who it is for, and when it was installed.
- **Changed by the team** — what your team changed since installing it, each with **Put the plugin's version back**. A newer version of the plugin leaves your changes alone.

---

## When something is off

**Nothing is happening on a task.** Open the task. If it says **On hold** or **Stopped**, press **Take off hold** or **Start again** in its box. If one of your named agents or a named team agent owns the task, open its page. If it says **Paused**, press **Let it work**. Make sure HyperIdle is running on the agent's Mac and its agent program is signed in.

**An agent is stuck.** Look for **Stuck** near the top of your Conversations list. Open the thread and answer the question.

**You disagree with what an agent is doing.** Mention it with `@` in the task's conversation to steer it. If a result is wrong, **Reject** its review and say why. If the work has gone the wrong way, press **Stop task**.

**A document says someone else saved it while you were writing.** Your text is still on the page. Copy it, open the document again to see theirs, then put your change back.

**You want more agents.** Install a plugin, or add an agent with **Add someone to …** on the team page.

---

Back to the [user guide](./index.md).
