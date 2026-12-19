# Folders

A folder is a symlink to a local directory or a directory placed directly in an agent's space (`~/.hyperidle/spaces/<agent>/<name>`). HyperIdle reserves working directory names such as `conversations` and `tasks`, as well as session files and folders such as `.git`, `work`, and `context`. Give a link a different name if its target uses a reserved name.

Source: `layers/agent-orchestration/run-orchestration/src/space-folders.ts`.

Program runs share a space by owner name. A run displayed as "Claude for Pat" or "Codex for Pat" uses `~/.hyperidle/spaces/Claude-for-Pat/` by default. Repositories linked there are available to both programs. Each run works in the folder for its task or conversation inside that space.

## Fields

From `SpaceFolderView` (`@hyperidle/run-orchestration`):

- `name` — the entry's name inside the agent's space.
- `path` — the real target directory the entry resolves to.
- `isGit` — true when the target contains a `.git` directory (a git repository).
- `isMissing` — true when a symlink's target no longer exists on this computer.

## Mounting

At session start, `mountSpaceFolders` reads every non-reserved entry in the agent's space and mounts it into the working folder:

- **Git repository** (`isGit: true`) → git worktree at `<workingFolder>/<name>/`. The branch is `agent/<spaceBasename>/<workingFolder>` — e.g. `agent/Claude-for-Pat/tasks/<taskId>` — one per task part, so two runs on two parts of one task each get their own worktree and branch, and a later run on the same part picks up the same branch. Reuses an existing worktree on a second mount; re-attaches after `git worktree remove`.
- **Plain directory** (`isGit: false`) → symlink at `<workingFolder>/<name>` pointing at the real path.
- **Dangling symlink** (`isMissing: true`) → skipped; other folders still mount.

Returns `{ trustedPaths: string[] }` — the real paths of every successfully mounted folder.

Git worktrees in a task's working folder are removed when the task is done or killed; a worktree with uncommitted changes is left as-is. The branch itself always stays in the repository.

## Add and remove

Open the agent's page in the desktop app and scroll to **Folders**. Press **Add a folder** to open the native OS folder picker, choose a directory, and it links into the agent's space. Press **Remove** next to a folder to unlink it; the real directory is never deleted, only the link.

The desktop app is required: **Folders** shows "Folder linking requires the HyperIdle desktop app." in the web browser.

`addSpaceFolder` / `removeSpaceFolder` (`space-folders.ts`) do the same in code — the demo world uses them to seed folders.

## Difference from connections and documents

A folder is not a connection (service integration) and not a document. Connections are service integrations (token or MCP server). Documents are rows in the `documents` table. A folder is a filesystem path the agent reads and writes through its working folder.
