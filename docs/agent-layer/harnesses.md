# Harnesses

A **harness** is the adapter that runs an agent program. Mention `@claude` or `@codex` in a thread to choose its program. The runner reads the run’s `users.program`, with `claude` mapping to `claude-code`. **Start** on a task uses Claude, and `edit_task` with `startRun: true` can supply another `program`. A named agent uses its saved harness settings.

## Discovery

The runner looks for `claude` and `codex` on the `PATH` your login shell gives (`crates/runner/src/pool.rs`, `shell_path.rs`). A program that is there can be used; the runner does not check its version or whether it is signed in. A run that cannot sign in fails when it starts.

The pool picks the least busy open slot; an agent's configured program restricts the choice. `HYPERIDLE_LOCAL_MAX_CONCURRENT` sets the limit per program (by default, four Claude runs and two Codex runs).

## The two families

### `codex` (OpenAI Codex CLI)

Auth: `codex login`.

**Session:** `codex app-server --stdio`. The runner starts a thread and sends prompts through JSON-RPC. It sends an answer to a waiting run as a new turn in that thread.

**MCP delivery:** MCP server config is passed as `-c` flags at spawn (`mcp_servers.hyperidle.url`, `bearer_token_env_var`, `default_tools_approval_mode`). The token is delivered via the `HYPERIDLE_MCP_TOKEN` env var (never inline), which `shell_environment_policy.exclude` keeps from the commands the agent runs.

**Return enforcement:** after each `turn/completed` without a return, the runner sends a reminder as a new turn. `CODEX_HOME` is always a folder in the agent's space: `<agentSpace>/.codex` for its own login, or `<agentSpace>/.codex-owner` for the owner's login. The owner-login folder links to the owner's `auth.json` and keeps the agent's own codex history, so a run signs in as the owner but never loads the owner's plugins, tool servers or settings from `~/.codex`.

### `claude-code` (Claude Code CLI)

Auth: `claude auth login`.

**Headless invocation:** the `claude` CLI in print mode with streamed JSON in and out (`crates/runner/src/lib.rs`).

**MCP delivery:** the server config is a private file that lasts as long as the run, named with `--mcp-config` (never inline, as it holds the token); with `--strict-mcp-config` only HyperIdle's tools are loaded. Session instructions are written to `AGENTS.md` and `CLAUDE.md`. Claude receives an answer to a waiting run on stdin.

**Return enforcement:** `.claude/settings.json` with a `hooks.Stop` entry whose command calls the return-status bridge.

## Session resumption

When the runner finds an [eligible session](../objects/session.md#thread-continuation), the runner starts the program again with the new message in the saved working folder.

| Harness | How |
|---|---|
| `claude-code` | `claude -p --resume <session-uuid>`, the message on stdin |
| `codex` | `thread/resume` JSON-RPC in a new app-server with the existing thread id |

## Bring your own key

HyperIdle holds no model API key. Each harness authenticates itself at login. An agent's `agent_run_config` names the harness and model; no key flows through HyperIdle.

## MCP bridge

Both programs reach HyperIdle's tools through a local MCP server the runner starts for each run, at `POST /api/mcp` on `127.0.0.1`. The same server serves `POST /api/mcp/return-status` for the return-gate check. Both routes require an `Authorization: Bearer <token>` header.

## Output

The runner reads each program's own output stream for what the agent did and the tokens it used.
