# Objects

The six things everything else is built on, plus plugins.

- **[Task](task.md)** — a unit of work. Has a state, an owner, a thread, and optionally subtasks. Killing a task kills its whole subtree.
- **[Thread](thread.md)** — a conversation attached to one host. Holds plain messages, reviews, questionnaires, verdicts, answers, and huddles.
- **[Document](document.md)** — a record in the `documents` table. Can be knowledge, a skill, a rule, an agent identity file, or a workflow prompt. Scope is factory, team, or user.
- **[User](user.md)** — a person, a named agent, or a program run. Each user has an inbox for notifications or work.
- **[Session](session.md)** — one agent run, started from its inbox. A run can wait for an answer. On a task, the next run reads the previous handover notes from the server.
- **[Documents in sessions](documents-in-sessions.md)** — how documents reach the agent: selection, scoring, the sandbox `knowledge/` tree, manifest, watcher, writeback.
- **[Folders](folders.md)** — per-agent space links pointing at directories on this computer, mounted into the working folder at session start.

Actions: `search_tasks open_task edit_task` | `search_threads open_thread send_message adjust_thread` | `search_documents open_document edit_document type_document` | `search_users open_user edit_user` | `search_plugins edit_plugin` | `search_workflows edit_workflow` | `search_sessions edit_session stop_session`.
Plus the agent-only `return_status`.

Source: `crates/server/src/`.
