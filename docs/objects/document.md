# Document

Every piece of written content — a knowledge article, a skill, a rule, an agent identity file, a workflow prompt — lives in one `documents` table.

Source: `crates/server/src/document_edit.rs`, `documents.rs`, `crates/domain/src/access.rs`.

## Fields

- `id`, `title`, `body`, `format`, `status`, `slot`, `scopeKind`, `scopeId`.
- `format` — `markdown`, or `html` for an app (see below).
- `icon` — one emoji, shown in the knowledge tree and before the title; null shows the plain page mark.
- `discipline` — who it is for: agents of that discipline get it as they work; empty reaches every agent. Discipline does not change who can read it.
- `parentKind`, `parentId`, `position` — tree position; no FK, no cascade.
- `confidence` (text), `meta` (JSON, including tags), `version`, `lastReadAt`, `lastUsedAt`.
- `createdAt`, `updatedAt`.

`open_document` also says how many others follow the document (`followers`): a person follows it with a `follow` on `document.changed` for its id, and is told when it changes — publishing included. Comments on it live in its thread (see [thread.md](thread.md#comments-on-a-document)).

## Apps

A document whose `format` is `html` is an app: its `body` is one whole HTML page with its own styles and scripts. It runs whole on its own page and in the pane beside a conversation or task (`?app=<id>`); where room is short — the conversation it was made in, its task's box — it shows as a card with its title and the page's `<meta name="description">` (else its `<title>`), read as text and never run.

A document is not the only app. A whole message can be one (see [thread.md](thread.md#message-types-closed)), and so can a task's description (see [task.md](task.md#description)). Each shows as the same card and opens in the same pane; find lists them all under Apps.

An app runs in a box sealed off from the app around it: a sandboxed frame with scripts allowed and nothing else, nested in a shell whose policy blocks every network request, embed and navigation away. It cannot reach HyperIdle's page, its key, storage or the network, so every image and font lives inside the page. The box is written once, in `crates/domain/src/app_page.rs`.

## Statuses

Four: `proposed`, `active`, `stale`, `archived`.

New documents default to `proposed`. A version mismatch refuses the edit with code `stale` and leaves the status alone. For Markdown files, [the runner merges and retries](documents-in-sessions.md).

## Slots

Five: `ordinary`, `skill`, `rule`, `agent_file`, `prompt`.

- `ordinary` — general knowledge.
- `skill` — a skill document used by agents.
- `rule` — a rule document used by agents.
- `agent_file` — an agent's identity file.
- `prompt` — a workflow step's prompt document; parented to `workflow` with the step's id.

## Scope

Three scope kinds: `factory`, `team`, `user`. `scopeId` holds the team id or user id; `factory`-scoped documents have no `scopeId`.

Default scope: the author's team when they are in exactly one (an agent always is); otherwise the calling task's team; otherwise `factory`.

Scope-narrowing cascade: moving a document to a narrower scope (`factory → team → user`) narrows all its descendants. Widening is refused.

## `as` (derived, never stored)

Three values: `memory`, `artifact`, `document`. Derived by the server:

- `artifact` — parent is a `task` or `thread`.
- `memory` — scope `user`, no parent, slot `ordinary`.
- `document` — everything else.

Moving a document out of a task or thread makes it a `document`. Moving it to `user` scope with no parent makes it a `memory`.

A named agent’s memory belongs to its user ID. When a program run writes with `as: "memory"`, the server saves the learning as shared knowledge. A write with a `discipline` goes to factory scope with that discipline. Other writes use the default scope, usually the run’s team. A person’s About document belongs to the person and can be loaded into the [working session](documents-in-sessions.md).

## Parent kinds

Five: `document`, `task`, `thread`, `agent`, `workflow`. No FK — the parent may not exist. Documents form a tree up to depth 32 (`crates/server/src/document_tree.rs`).

Clients may parent to `document`, `task`, or `thread`. `agent` and `workflow` parents are internal-only (`forbidden_parent_kind`).

## Visibility

`can_read_document`: factory and team scope → everyone (a team-scoped document sits in that team's space and reaches that team's agents' context, but every person reads it); user scope with the ordinary slot → only that user and whoever owns them; task- or thread-parented artifacts → everyone. Code: `crates/domain/src/access.rs`.

## Unique slot per parent

A singular-slot unique index (`doc_parent_slot_uq`) allows one document per non-ordinary slot under each parent.

## Typing

`type_document` `{id, version, title?, body?}` writes a Markdown document while somebody types in it: same rules as `edit_document`, and a write on an older version is refused as `stale` with the present title and text. Only the topic `typing:<id>` is told. History, notices, workflows and readers hear of one change per burst, by whoever typed last: 1.2 s after the last key, at the latest 10 s after the first, and always before any other write to the document. The open burst is the row in `document_typing` (`crates/server/src/document_typing.rs`).

In the Mac app, whoever writes a Markdown document sends it this way at the first key and then at most every 0.3 s, one write at a time, and follows `typing:<id>`. Newer text is merged into the open editor by lines (`crates/editor/src/take_in.rs`), so everyone writes into one text: different lines and table cells both stay, and in one line or cell the last to send wins. A column one adds or removes leaves the others’ cells in place; what was written in a removed column goes with it. Only a person's own changes are sent; taking in another's text sends nothing. Done, Publish, a discipline pick and comments that change the text wait until the typing is accepted (`applications/native/src/typing.rs`). App pages are saved whole with `edit_document`. Writers of one Markdown document also see each other’s cursors: nothing is stored, each window says `{"type":"cursor","document":…,"version":…,"at":…}` (a byte of that version’s body; without the two: gone) on its live connection, and the server passes it with `user` to whoever follows `typing:<id>` (`applications/native/src/cursors.rs`).

## History

Every write appends a `changes` row, a burst of typing one for all of it. The `changes` table is the document's history — no separate history table.

## Live push

Writes push on `document:<id>` (the document's own topic) and `documents` (the broad topic).

## Read counters

`lastReadAt` is updated only on `open_document` calls, not on session assembly reads.
