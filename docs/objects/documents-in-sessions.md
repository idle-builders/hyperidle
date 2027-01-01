# Documents in Sessions

How documents reach an agent: which sessions get them, how they are selected, the sandbox layout, and how writes sync back.

Source: `crates/server/src/documents.rs`, `crates/runner/src/context.rs`, `bake.rs`, `worker/writeback.rs`.

## Which sessions get documents

Task sessions, knowledge sessions, and program runs started in a thread can load a `knowledge/` tree. A named agent’s turn in a thread gets the conversation and its identity. A resumed session uses its working folder.

The runner calls `search_documents({ forSession: { about, teamId, people } })` as the agent. The request uses the task description or title, the workflow trigger, or the message that starts a program run. For tasks, `people` includes the agent’s owner and the people in the task thread. A program run in a thread asks for the sender’s About document. An owned agent’s workflow asks for its owner’s About document.

## Selection

The server (`documents.rs`) skips archived documents and selects by scope.

1. Factory-scoped ordinary documents.
2. Team-scoped ordinary documents (the agent's team, if any).
3. User-scoped ordinary documents (the agent's own).
4. Active capability documents (`skill`, `rule`, `agent_file` slot) — appended after ranking, not ranked themselves.

Ordinary documents, skills, and rules reach an agent when their discipline is empty or matches the agent’s, ignoring case. The agent’s identity and requested people’s About documents are included separately.

## Scoring

No budget or cutoff: every scope-and-discipline-selected item is returned. Documents are written as real files in the session sandbox, not inlined into a prompt, so there is nothing to fit into a token budget. Ranking uses title and tag matches, recency over 30 days, and the stored confidence score.

Factory-scoped items rank alongside team- and user-scoped items; none are held back.

Usage counters (`lastUsedAt`) are bumped in a batched update after selection.

## Sandbox layout

The assembled documents are written as files into `knowledge/` inside the session sandbox:

- A document with children becomes a folder with its body in `index.md` and its children inside.
- Rules land in `knowledge/rules`. Skills are written as `SKILL.md` files under `.claude/skills` and `.agents/skills`.
- A leaf keeps its title’s extension or gets `.md` (`.html` for an app). An eight-character suffix before the extension tracks moves.
- The agent’s identity goes in its instructions. A person’s About document is editable under `knowledge/people`. Changes sync back to the same document.

`context/session.toon` holds a flat key-value summary of task, ancestors, agent, and team. Written from the context the runner built for the run; no DB reads at session start.

`.fabric/manifest.json` records the document id, file path, version, and scope for every assembled item.

## Watcher and writeback

The runner looks at `knowledge/` and `work/` every 250ms and saves once they have been quiet for 500ms.

Writeback rules by path:

| Path | Action |
|---|---|
| `knowledge/<file>` | Create or update document via `edit_document`; a new `.html` file becomes an app (`format: html`) |
| `knowledge/<dir>/` | Create folder document |
| `work/session-notes.md` or `work/task-notes.md` | Write `sessions.notes` directly |
| Anything else in `work/` | Ignored |

**Move detection.** A rename is detected by the `_<id8>` suffix in the filename. A file moved within `knowledge/` is a reparent of the document that carries that id, not a delete + create.

**Writing beside others.** The runner merges Markdown changes line by line. If both writers changed the same line or table cell, the agent’s version wins. Table columns one writer adds or removes keep the other’s cells in their places; a removed column goes with what was written in it. After a stale save the runner reads the latest document, merges and tries again up to five times. If the fifth retry also fails, the runner drops the rest of the batch. The file needs another write to trigger a new save, even at the end of the run. For HTML app pages the runner discards a stale save and uses the current version for the next write.

**Deletes.** Deleting a file from `knowledge/` does not delete the document. The watcher ignores delete events.

**Directory (folder) items.** Creating a directory in `knowledge/` materialises a document with no body (a folder node). Directory items get their own manifest entries.

## Ancestors

Each ordinary document in the assembled set has its parent chain resolved when it is selected. The parent chain is used to build the `knowledge/` folder tree so an agent sees documents nested correctly.
