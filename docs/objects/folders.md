# Folders

A folder is a symlink to a local directory or a directory placed directly in an agent's space (`<workspace>/spaces/<agent>/<name>`, in `~/Library/Application Support/HyperIdle Native/`). HyperIdle reserves working directory names such as `conversations` and `tasks`, as well as session files and folders such as `.git`, `work`, and `context`. Give a link a different name if its target uses a reserved name.

Source: `crates/runner/src/folders.rs`, `mounts.rs`.

Program runs share a space by owner name. A run displayed as "Claude for Pat" or "Codex for Pat" uses `spaces/Claude-for-Pat/`. Repositories linked there are available to both programs. Each run works in the folder for its task or conversation inside that space.

## Fields

What the folder list shows:

- `name` — the entry's name inside the agent's space.
- `path` — the real target directory the entry resolves to.
- `isGit` — true when the target contains a `.git` directory (a git repository).
- `isMissing` — true when a symlink's target no longer exists on this computer.

## Mounting

At session start, the runner reads every non-reserved entry in the agent's space and mounts it into the working folder:

- **Git repository** (`isGit: true`) → git worktree at `<workingFolder>/<name>/`. The branch is `agent/<spaceBasename>/<workingFolder>` — e.g. `agent/Claude-for-Pat/tasks/<taskId>` — one per task part, so two runs on two parts of one task each get their own worktree and branch, and a later run on the same part picks up the same branch. Reuses an existing worktree on a second mount; re-attaches after `git worktree remove`.
- **Plain directory** (`isGit: false`) → symlink at `<workingFolder>/<name>` pointing at the real path.
- **Dangling symlink** (`isMissing: true`) → skipped; other folders still mount.

Git worktrees in a task's working folder are removed when the task is done or killed; a worktree with uncommitted changes is left as-is. The branch itself always stays in the repository.

## Add and remove

Open the agent's page in the Mac app and scroll to **Folders**. Press **Add a folder** to open the Mac folder picker, choose a directory, and it links into the agent's space. Press **Remove** next to a folder to unlink it; the real directory is never deleted, only the link.

## Difference from documents

Documents are rows in the `documents` table. A folder is a filesystem path the agent reads and writes through its working folder.
