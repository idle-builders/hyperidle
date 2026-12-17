/**
 * Codex MCP configuration for the bridge and plugin servers.
 */

interface HarnessMcpConfigParams {
	/** Which binary's config dialect to produce. */
	readonly dialect: "codex-toml";
	/** Absolute path of the per-session sandbox directory. */
	readonly sandboxPath: string;
	/** Full MCP URL: ${mcpBaseUrl}/api/mcp/${token} */
	readonly mcpUrl: string;
	/** 64-char hex bridge session token. */
	readonly token: string;
	/**
	 * Additional local paths to declare trusted, beyond the sandbox itself —
	 * the session's mounted filesystems (the filesystem
	 * primitive is what declares trusted directories; the harness is told what
	 * it declares, in whatever form that harness understands). Currently only
	 * the codex-toml dialect acts on this — codex is the harness with a trust
	 * precondition; the field is threaded generically so a future harness with
	 * the same shape of check does not need a parallel param.
	 */
	readonly trustedPaths?: readonly string[];
}

interface HarnessMcpConfigResult {
	/**
	 * For codex-toml: { HYPERIDLE_MCP_TOKEN: token } — must be injected onto
	 * the spawn env OUTSIDE the envAllowlist (per-session, not from process.env).
	 */
	readonly tokenEnv?: Record<string, string>;
}

/** Write the per-session MCP config file for a CLI binary. Returns tokenEnv for the spawn env. */
function writeHarnessMcpConfig(params: HarnessMcpConfigParams): HarnessMcpConfigResult {
	const { sandboxPath, mcpUrl, token, trustedPaths } = params;
	return writeCodexToml({ sandboxPath, mcpUrl, token, trustedPaths });
}

// ── codex-toml dialect ────────────────────────────────────────────────────────

function writeCodexToml(params: {
	sandboxPath: string;
	mcpUrl: string;
	token: string;
	trustedPaths?: readonly string[];
}): HarnessMcpConfigResult {
	// @lore: codex-toml no-file — bridge + trust passed as -c flags at spawn (buildArgs/startSession); token still travels via HYPERIDLE_MCP_TOKEN env var
	const { token } = params;
	return { tokenEnv: { HYPERIDLE_MCP_TOKEN: token } };
}

/**
 * Escape a value for a TOML basic string (used for -c flag values and table keys).
 * @lore: escapeTomlString — single-pass regex; replace chain misses control chars → "invalid string"; TOML requires full escape; one pass avoids double-escape
 */
export function escapeTomlString(value: string): string {
	// biome-ignore lint/suspicious/noControlCharactersInRegex: matching control characters IS the point of this escape function.
	return value.replace(/[\\"\n\r\t\x00-\x1f\x7f]/g, (ch) => {
		switch (ch) {
			case "\\":
				return "\\\\";
			case '"':
				return '\\"';
			case "\n":
				return "\\n";
			case "\r":
				return "\\r";
			case "\t":
				return "\\t";
			case "\b":
				return "\\b";
			case "\f":
				return "\\f";
			default:
				return `\\u${ch.charCodeAt(0).toString(16).padStart(4, "0")}`;
		}
	});
}

// ── Plugin stdio MCP entries ──────────────────────────────────────────────────

/**
 * A plugin-contributed stdio MCP server, already template-expanded.
 * Fields match the standard MCP stdio server config shape.
 */
export interface PluginStdioServer {
	readonly key: string;
	readonly config: Record<string, unknown>;
}

/**
 * Build -c flag args for plugin-contributed stdio MCP servers (codex-toml dialect).
 * Each entry expands to one or more `key=value` strings to pass as `-c key=value` to codex.
 * Returns raw -c arg values (without the leading "-c") — the caller interleaves them.
 */
export function buildCodexPluginConfigArgs(servers: ReadonlyArray<PluginStdioServer>): string[] {
	const args: string[] = [];
	for (const { key, config } of servers) {
		if (typeof config.command === "string") {
			args.push(`mcp_servers.${key}.command="${escapeTomlString(config.command)}"`);
		}
		if (Array.isArray(config.args)) {
			const argsToml = (config.args as unknown[])
				.map((a) => `"${escapeTomlString(String(a))}"`)
				.join(", ");
			args.push(`mcp_servers.${key}.args=[${argsToml}]`);
		}
		if (config.cwd !== undefined) {
			args.push(`mcp_servers.${key}.cwd="${escapeTomlString(String(config.cwd))}"`);
		}
		if (config.env && typeof config.env === "object") {
			const entries = Object.entries(config.env as Record<string, unknown>).map(
				([k, v]) => `${k}="${escapeTomlString(String(v))}"`,
			);
			if (entries.length > 0) args.push(`mcp_servers.${key}.env={${entries.join(", ")}}`);
		}
	}
	return args;
}

export { writeHarnessMcpConfig };
