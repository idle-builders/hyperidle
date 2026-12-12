import { execFile } from "node:child_process";
import { promisify } from "node:util";

const execFileAsync = promisify(execFile);

// Delimit the exported PATH so shell startup and logout messages cannot replace it.
const readPath = "/usr/bin/printf '\\036'; /usr/bin/printenv PATH && /usr/bin/printf '\\037'";

interface ShellPathOptions {
	timeoutMs?: number;
	platform?: NodeJS.Platform;
}

// @lore: resolveShellPath — Finder and login launches get a bare PATH, so the runner needs the login shell's PATH to find agent programs.
export async function resolveShellPath({
	platform = process.platform,
	timeoutMs = 3_000,
}: ShellPathOptions = {}): Promise<string | undefined> {
	if (platform !== "darwin") return undefined;

	try {
		const { stdout } = await execFileAsync(process.env.SHELL || "/bin/zsh", ["-lc", readPath], {
			timeout: timeoutMs,
			killSignal: "SIGKILL",
		});
		const start = stdout.indexOf("\x1e");
		const end = stdout.indexOf("\n\x1f", start + 1);
		if (start === -1 || end === -1) return undefined;
		return stdout.slice(start + 1, end) || undefined;
	} catch {
		return undefined;
	}
}
