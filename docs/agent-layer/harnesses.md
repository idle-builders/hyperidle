# Harnesses

A **harness** is the adapter that runs an agent program. Mention `@claude`, `@codex`, `@opencode`, or `@cursor-agent` in a thread to choose its program. The runner maps the run’s `users.program` to an adapter type, with `claude` mapping to `claude-code`. **Start** on a task uses Claude, and `edit_task` with `startRun: true` can supply another `program`. A named agent uses its saved harness settings.

## Capability descriptor

Harness discovery reports a `HarnessCapabilityDescriptor` (`framework/harness-capability/src/harness/harness-capability-descriptor.ts`). The key fields:

| Field | What it is |
|---|---|
| `type` | `"claude-code"` · `"codex"` · `"opencode"` · `"cursor-agent"` |
| `authAction` | How to authenticate (kind, label, command) |
| `discovery` | Readiness state: `missing · installed · unauthenticated · ready · unavailable` |
| `models` | List of model descriptors the harness accepts |
| `returnEnforcement` | How HyperIdle enforces the return for this adapter, when reported in the descriptor |

`returnEnforcement` is declared on `HarnessCapabilities` in `framework/harness-protocol/src/harness/harness-adapter.ts` and is the enforcement channel used by the [return gate](./return-gate.md).

The descriptor describes the harness only. What an agent can reach through connections is a separate concept — see [connections](../architecture/connections.md).

## Discovery

`discoverLocalHarnesses()` (`layers/agent-execution/harness-registry/src/harness-discovery.ts`) probes the four families concurrently. Probes run version and auth-status commands — never provider credential files, never token values.

| State | Meaning |
|---|---|
| `missing` | Binary not found on PATH |
| `installed` | Binary present; auth state unknown |
| `unauthenticated` | Binary present; user must run the CLI login flow |
| `ready` | Binary present and authenticated |
| `unavailable` | Cannot be used; explicit reason provided |

The adapter pool (`layers/agent-execution/harness-registry/src/adapter-pool.ts`) selects the least-loaded eligible adapter with an open slot. A configured harness type restricts the selection.

## The person's own setup

HyperIdle is the coordination layer on top of these programs, not a replacement for how they are set up. A run loads everything the person installed outside HyperIdle — plugins, skills, settings, tool servers, global instructions — as in their own terminal, and HyperIdle adds its own pieces (its MCP server, the return hook) on top.

- **Owner's login** (the default): the run uses the person's own harness home — `~/.claude` (or `CLAUDE_CONFIG_DIR`), `~/.codex` (or `CODEX_HOME`), `~/.config/opencode` (or `XDG_CONFIG_HOME` and opencode's config variables), `~/.cursor` (or `CURSOR_CONFIG_DIR`). Its history lands there too, like any terminal session.
- **Agent's own login** (claude, codex): the run uses a login folder in the agent's space (`<agentSpace>/.claude` or `<agentSpace>/.codex`) holding the agent's own credentials, with the person's setup linked in from their harness home (`layers/agent-execution/harness-registry/src/person-setup.ts`). An entry the agent's folder already holds stays the agent's own. Claude keeps user MCP servers in the same file as the signed-in account, so the person's servers reach an own-login claude run as an extra `--mcp-config` file instead.
- A run gets a fixed set of environment variables, not the person's whole shell. A tool that needs another variable from the shell does not see it.

## The four families

### `codex` (OpenAI Codex CLI)

Auth: `native_cli_login` → `codex login`. Discovery: `codex --version`; `codex login status` (checks "Logged in using" on stdout or stderr).

**Session:** `codex app-server --stdio`. The runner starts a thread and sends prompts through JSON-RPC. It sends an answer to a waiting run as a new turn in that thread.

**MCP delivery:** MCP server config is passed as `-c` flags at spawn (`mcp_servers.hyperidle.url`, `bearer_token_env_var`, `default_tools_approval_mode`). The token is delivered via `HYPERIDLE_MCP_TOKEN` env var (never inline).

**Return enforcement:** `settings-codex` — in-process gate. The adapter calls the return-status bridge after each `turn/completed` event.

### `claude-code` (Claude Code CLI)

Auth: `native_cli_login` → `claude auth login`. Discovery: `claude --version`; `claude auth status` JSON-parsed for `loggedIn: true`.

**Headless invocation:** `CliHarnessAdapter(CLAUDE_CLI_CONFIG)` — the `claude` CLI; there is no SDK adapter.

**MCP delivery:** The provisioner writes `.mcp.json` in the working folder. It writes session instructions to `AGENTS.md` and `CLAUDE.md`. Claude receives an answer to a waiting run on stdin.

**Return enforcement:** `settings-claude` — `.claude/settings.json` with a `hooks.Stop` entry whose command calls the return-status bridge.

### `opencode` (OpenCode CLI)

Auth: `native_cli_login` → `opencode providers login`. Discovery: `opencode --version`; `opencode providers list`.

**Session:** `opencode serve --port 0`. The runner sends prompts and answers through the serve API using the OpenCode session ID. Model IDs include the provider, as in `openrouter/…`.

**MCP delivery:** The adapter writes `opencode.json` in the working folder.

**Return enforcement:** `process-reengage`. The adapter checks the return gate when OpenCode goes idle and sends a follow-up prompt to the same session when the gate asks for a return.

### `cursor-agent` (Cursor Agent)

Auth: `native_cli_login` → `cursor-agent login`. Discovery: `cursor-agent --version`; `cursor-agent status`.

**Headless invocation:** `cursor-agent -p {{prompt}} --print --output-format stream-json --model {{model}} --trust --approve-mcps`. Auth is inherited from the Cursor login. Event shapes match claude-code's, so it reuses the `claude-stream-json` dialect.

**MCP delivery:** `writeCliMcpConfig({ dialect: "cursor-json" })`.

**Return enforcement:** `none`. The runner checks the return when the process exits. An answer goes to the Cursor conversation by resuming its saved ID. See [Return gate](./return-gate.md).

## Bring your own key

HyperIdle holds no model API key. Each harness authenticates itself at login. An agent's `agent_run_config` names the harness and model; no key flows through HyperIdle.

## MCP bridge

CLI harnesses reach HyperIdle's tool registry through the stateful MCP bridge at `POST /api/mcp/:token` (`layers/agent-execution/harness-registry/src/mcp/`). One bridge instance per session token; the bridge stores a `WebStandardStreamableHTTPServerTransport` per token. The same route serves `POST /api/mcp/:token/return-status` — the return-gate adjudication endpoint.

## Event normalization

Raw harness output is normalized to the `HarnessEvent` union (`framework/harness-protocol/src/harness/harness-events.ts`) before consumers see it. The normalizer (`layers/agent-execution/harness-registry/src/harness-event-normalization.ts`) handles dialect differences across families. Event types: `token_usage`, `tool_call`, `completion`, `error`.
