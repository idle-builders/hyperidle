import { execFile } from "node:child_process";
import { statSync } from "node:fs";
import { homedir } from "node:os";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

// Delimit the exported PATH so shell startup and logout messages cannot replace it.
const readPath = "/usr/bin/printf '\\036'; /usr/bin/printenv PATH && /usr/bin/printf '\\037'";

// @lore: resolveShellPath — -ilc reads ~/.zprofile and ~/.zshrc; -l alone skips ~/.zshrc so ~/.local/bin is missed; fallback dirs cover slow/absent shell.
const DEFAULT_FALLBACK_DIRS = [
	"/opt/homebrew/bin",
	"/usr/local/bin",
	`${homedir()}/.local/bin`,
	`${homedir()}/.bun/bin`,
	`${homedir()}/.npm-global/bin`,
];

interface ShellPathOptions {
	timeoutMs?: number;
	platform?: NodeJS.Platform;
	fallbackDirs?: string[];
}

export async function resolveShellPath({
	platform = process.platform,
	timeoutMs = 3_000,
	fallbackDirs = DEFAULT_FALLBACK_DIRS,
}: ShellPathOptions = {}): Promise<string | undefined> {
	if (platform !== "darwin") return undefined;

	let shellPath: string | undefined;
	try {
		const { stdout } = await execFileAsync(process.env.SHELL || "/bin/zsh", ["-ilc", readPath], {
			timeout: timeoutMs,
			killSignal: "SIGKILL",
		});
		const start = stdout.indexOf("\x1e");
		const end = stdout.indexOf("\n\x1f", start + 1);
		if (start !== -1 && end !== -1) {
			shellPath = stdout.slice(start + 1, end) || undefined;
		}
	} catch {
		// shell failed; rely on fallback dirs below
	}

	const base = shellPath ?? process.env.PATH ?? "";
	const inBase = new Set(base.split(":").filter(Boolean));
	const toAdd = fallbackDirs.filter((dir) => {
		if (inBase.has(dir)) return false;
		try {
			return statSync(dir, { throwIfNoEntry: false })?.isDirectory();
		} catch {
			return false;
		}
	});

	if (toAdd.length === 0) return shellPath;
	return [base, ...toAdd].filter(Boolean).join(":");
}
