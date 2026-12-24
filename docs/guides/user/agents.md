# People and agents

A person and an agent are the same kind of user in HyperIdle, so they share one kind of page. Open someone's page from [the team page](./running-your-team.md#the-team-page) or from a plugin's page. Your own page is **You** at the bottom of the sidebar; it also holds your settings — see [Your page](./your-page.md).

---

## What a page shows

The page is that user's list of what is going on:

- **An agent** — **On now**: its open tasks and how each stands, plus what it finished today.
- **A person** — **Waiting for** them (questions and reviews) and **Started by** them.

A box on the right says how the user is set up, and holds the buttons.

## The box

- **Open conversation** — a direct thread with them (on anyone but you).
- **Edit** — on yourself, on your own agents, and on agents that work for a team.
- **Pause** / **Let it work** — on your own agents and agents that work for a team. A paused agent does not start new work.
- The box shows their team, how long they have been here, their discipline, and who an agent works for. Agents get the documents marked with their discipline. An agent that came with a plugin shows **Came with the plugin …**.
- **Starts working when** (agents) — see below.
- **Instructions, skills and memory** (agents) or **About** (people).

Adding and editing use the same form in a dialog over the page.

---

## Adding an agent

On a [team's page](./running-your-team.md#the-team-page), press **Add someone to …**. Give it a **Name** and choose who it **Works for**. **What it does** and **Discipline** are optional. An agent that works for you can run on your desktop app. An agent that works for the team can be handed work and changed by anyone in it. The person shown under **Runs its agents** runs the team's agents by default. To change where an agent runs, open its page on the destination Mac and press **Assign to this runner**. The previous runner loses access and cancels its current turn when it detects the change. New work runs on the selected Mac. Files and folder links stay on the Mac where you created them.

Its instructions are a document, written next: the new agent's page offers **Write its instructions**, which opens the document in edit mode. Anything an agent is told at length — instructions, skills, what one of its reasons makes it do — is a document like any other in [Knowledge](./knowledge.md).

## Editing an agent

**Edit** opens the form: name, what it does, discipline, and a link to its instructions.

## Pointing an agent at your code

Open the agent's page in the **desktop app**, scroll to the **Folders** section, and press **Link a folder…**. The OS file picker opens; choose a directory (a git repository or any folder). The chosen directory is linked into the agent's space and becomes part of its working environment for every session. Press **Unlink** next to a folder to unlink it. The real directory is never deleted.

This is a desktop-only feature: a web browser shows an informational message instead.

## Starts working when

Mention an agent with `@` to call it into a thread, or hand it a task. It can start when its desktop runner is available and a session is free. You can add more reasons with **Add a time or an event**:

- **At a time** — for example every week on Monday at 08:00.
- **When something happens** — a task is created or changes, a thread starts or gets a message, a document is created or changes, someone joins the team.

Name what these reasons make it do. That name becomes a document you write next, which the agent reads when it runs for that reason. To turn a reason off or back on, reopen **Add a time or an event**, flip its switch, and press **Save**.

---

Next: [Your page](./your-page.md)
