import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

/** What the person installed into a harness's home, apart from their login and history. */
const PERSON_SETUP = {
	claude: {
		home: (): string => process.env.CLAUDE_CONFIG_DIR || path.join(os.homedir(), ".claude"),
		entries: [
			"settings.json",
			"CLAUDE.md",
			"plugins",
			"skills",
			"agents",
			"commands",
			"hooks",
			"rules",
			"output-styles",
		],
	},
	codex: {
		home: (): string => process.env.CODEX_HOME || path.join(os.homedir(), ".codex"),
		entries: [
			"config.toml",
			"AGENTS.md",
			"AGENTS.override.md",
			"agents",
			"hooks.json",
			"plugins",
			"skills",
			"prompts",
			"rules",
		],
	},
} as const;

/**
 * Gives an agent running on its own login the person's setup: each setup entry in the
 * person's harness home is linked into the agent's home. An entry the agent home
 * already holds stays the agent's own.
 */
export function linkPersonSetup(harness: keyof typeof PERSON_SETUP, agentHome: string): void {
	const { home, entries } = PERSON_SETUP[harness];
	const personHome = home();
	fs.mkdirSync(agentHome, { recursive: true });
	for (const entry of entries) {
		const source = path.join(personHome, entry);
		if (!fs.existsSync(source)) continue;
		try {
			fs.symlinkSync(source, path.join(agentHome, entry));
		} catch (error) {
			if ((error as NodeJS.ErrnoException).code !== "EEXIST") throw error;
		}
	}
}

/**
 * The person's user-scoped claude MCP servers, written as an extra `--mcp-config` file in
 * the agent's own claude home; undefined when the agent defines them all itself.
 * @lore: claude keeps user MCP servers and the signed-in account in one .claude.json — it cannot be linked into an own-login home
 */
export function personClaudeMcpFile(agentHome: string): string | undefined {
	const personConfigDir = process.env.CLAUDE_CONFIG_DIR || os.homedir();
	const personServers = readClaudeMcpServers(path.join(personConfigDir, ".claude.json"));
	const agentServers = readClaudeMcpServers(path.join(agentHome, ".claude.json"));
	const inherited = Object.entries(personServers).filter(([name]) => !(name in agentServers));
	if (inherited.length === 0) return undefined;
	const file = path.join(agentHome, "person-mcp.json");
	// Write under a temp name, then rename over: two runs on one space never read half a file.
	const temp = `${file}.${process.pid}.tmp`;
	fs.writeFileSync(temp, JSON.stringify({ mcpServers: Object.fromEntries(inherited) }), {
		mode: 0o600,
	});
	fs.renameSync(temp, file);
	return file;
}

function readClaudeMcpServers(file: string): Record<string, unknown> {
	if (!fs.existsSync(file)) return {};
	try {
		const config = JSON.parse(fs.readFileSync(file, "utf-8")) as {
			mcpServers?: Record<string, unknown>;
		} | null;
		return config?.mcpServers ?? {};
	} catch (error) {
		if (error instanceof SyntaxError) return {};
		throw error;
	}
}
