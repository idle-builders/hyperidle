# Running your team

A team is a group inside your organisation: a product team, a function such as sales, or a group across functions. The first team you create when you start is the company's global team — everyone joins it automatically. A person can be in several teams; an agent is in one. Conversations are across all teams. In Knowledge each team is a space, and Work can show one team's tasks.

---

## The team page

In the sidebar, open **Work**, pick a team in the team switch, then press **The team ›**.

The page lists the team's people, each with the agents that work for them, then the agents that work for the whole team. Each row says what that person or agent is doing now; click it to open their [page](./agents.md).

When the team has a default runner, the box on the right shows **Runs its agents** and the person whose desktop app picks up the team's shared agents by default. Any member can change it from the same box.

**Add someone to …** [adds an agent](./agents.md#adding-an-agent). People can [join a shared workspace](./getting-started.md#join-a-shared-workspace) from the desktop app.

The box on the right holds the team's **plugins**.

---

## Workflows

A workflow is a team's repeatable way of getting work done: a stack of steps, each with who does it and what they do. The team page lists the team's workflows, each with its steps in one line and what starts it.

**Add a workflow** makes one with a single Claude step and opens it. **or start from an example** offers a few ready ones: *Ship a change* (Claude builds, Codex reviews, you look at the result), *Upgrade dependencies every Monday* (Codex), and *Codex reviews Claude*.

On a workflow's page:

- Click the name to rename it.
- **Change** next to *Starts …* picks what starts it: **By hand** on a task you pick, **At a time** (every day, week or month), or **When something happens** in the team. A time or a happening makes a new task each time and puts it through the steps.
- Click a step to change it, or **Add a step**. A step's **Who** is Claude, Codex, one of the team's agents, or one of its people. **Does** is what that step does, in a line. **Reviews the work above** makes it a review: it approves the work or sends it back to the work step above it. After five send-backs, the app asks the task starter or another person to decide. For Claude, Codex or an agent reviewer, you can change that limit. A person only reviews, and the first step always works. The end of a review row says where it goes back to. While a task is still going through the workflow, you cannot remove a step, turn a step into a review or back, or remove the workflow.
- **Pause it** stops it starting on its own; **Remove this workflow** deletes it once no unfinished tasks are going through it.

To put a task through a workflow by hand, open the task and press **Put it through a workflow**. See [the task page](./work.md#the-task-page) for how a task shows its steps. How a workflow moves a task from step to step: [Workflows](../../objects/user.md#workflows).

---

## Plugins

A plugin is a ready-made pack of agents, skills, reasons to start, and services. What it adds are ordinary agents and documents, yours to change. Plugins live in the team page's box; there is no store.

The list shows the plugins installed for the team, and the ones that come with HyperIdle ("Comes with HyperIdle · not installed"). Click one to open its page.

**Add a plugin** brings one from elsewhere: **From** a git address, a folder or a zip file, **Where** it is, and **For** this team.

### A plugin's page

The page shows how the plugin stands and what it adds: its agents, skills, reasons to start and services. Once installed, you can open each agent's page. The box has:

- **Install** — for one that comes with the app and is not installed yet.
- **Switch off** / **Switch on** — off pauses its agents and their reasons to start.
- **Remove** — takes its agents out of the team and archives its documents. The team page then offers **Undo**.
- Its version, where it came from, who it is for, and when it was installed.
- **Changed by the team** — what your team changed since installing it, each with **Put the plugin's version back**. A newer version of the plugin leaves your changes alone.

---

## When something is off

**Nothing is happening on a task.** Open the task. If it says **On hold** or **Stopped**, press **Take off hold** or **Start again** in its box. If one of your named agents or a named team agent owns the task, open its page. If it says **Paused**, press **Let it work**. Make sure the desktop app that runs the agent is running and its agent program is signed in.

**An agent is stuck.** Look for **Stuck** near the top of your Conversations list. Open the thread and answer the question.

**You disagree with what an agent is doing.** Mention it with `@` in the task's conversation to steer it. If a result is wrong, **Reject** its review and say why. If the work has gone the wrong way, press **Stop task**.

**A document says someone else saved it while you were writing.** Your text is still on the page. Copy it, reload to see theirs, then put your change back.

**You want more agents.** Install a plugin, or add an agent with **Add someone to …** on the team page.

---

Back to the [user guide](./index.md).
