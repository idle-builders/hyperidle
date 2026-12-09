import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";

/** What the person installed into a harness's home, apart from their login and history. */
const PERSON_SETUP = {
	claude: {
		home: (): string => process.env.CLAUDE_CONFIG_DIR ?? path.join(os.homedir(), ".claude"),
		entries: [
			"settings.json",
			"CLAUDE.md",
			"plugins",
			"skills",
			"agents",
			"commands",
			"output-styles",
		],
	},
	codex: {
		home: (): string => process.env.CODEX_HOME ?? path.join(os.homedir(), ".codex"),
		entries: ["config.toml", "AGENTS.md", "plugins", "skills", "prompts", "rules"],
	},
} as const;

/**
 * Gives an agent running on its own login the person's setup: each setup entry in the
 * person's harness home is linked into the agent's home. An entry the agent home holds
 * as a real file stays the agent's own.
 */
export function linkPersonSetup(harness: keyof typeof PERSON_SETUP, agentHome: string): void {
	const { home, entries } = PERSON_SETUP[harness];
	const personHome = home();
	fs.mkdirSync(agentHome, { recursive: true });
	for (const entry of entries) {
		const source = path.join(personHome, entry);
		const link = path.join(agentHome, entry);
		const current = lstatOrNull(link);
		if (current && !current.isSymbolicLink()) continue;
		if (!fs.existsSync(source)) {
			if (current) fs.rmSync(link);
			continue;
		}
		if (current && fs.readlinkSync(link) === source) continue;
		// Link under a temp name, then rename over: two runs on one space never see a missing link.
		const temp = `${link}.${process.pid}.tmp`;
		fs.rmSync(temp, { force: true });
		fs.symlinkSync(source, temp);
		fs.renameSync(temp, link);
	}
}

function lstatOrNull(p: string): fs.Stats | null {
	try {
		return fs.lstatSync(p);
	} catch {
		return null;
	}
}
