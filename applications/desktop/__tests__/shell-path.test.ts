import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resolveShellPath } from "../src/shell-path.js";

const finderPath = "/usr/bin:/bin:/usr/sbin:/sbin";
const loginPath = "/opt/homebrew/bin:/Users/test/.local/bin:/Users/test/My Tools/bin";
let directory: string;

function useShell(script: string): void {
	const shell = join(directory, "login-shell");
	writeFileSync(shell, `#!/bin/sh\n${script}\n`, { mode: 0o700 });
	vi.stubEnv("SHELL", shell);
}

beforeEach(() => {
	directory = mkdtempSync(join(tmpdir(), "hyperidle-shell-path-"));
	vi.stubEnv("PATH", finderPath);
});

afterEach(() => {
	vi.unstubAllEnvs();
	rmSync(directory, { recursive: true, force: true });
});

describe("resolveShellPath", () => {
	it("reads PATH from the login shell, ignoring startup and logout messages", async () => {
		useShell(`
			[ "$1" = "-lc" ] || exit 1
			[ "$PATH" = "${finderPath}" ] || exit 1
			export PATH="${loginPath}:$PATH"
			echo "Starting shell"
			/bin/sh -c "$2"
			echo "Leaving shell"
		`);

		await expect(resolveShellPath({ platform: "darwin" })).resolves.toBe(
			`${loginPath}:${finderPath}`,
		);
	});

	it.each([
		{ name: "exits unsuccessfully", script: "exit 1" },
		{ name: "exits before running the command", script: "echo 'Starting shell'; exit 0" },
		{ name: "exports an empty PATH", script: 'export PATH=""; /bin/sh -c "$2"' },
	])("falls back when the shell $name", async ({ script }) => {
		useShell(script);
		await expect(resolveShellPath({ platform: "darwin" })).resolves.toBeUndefined();
	});

	it("falls back when the shell cannot be started", async () => {
		vi.stubEnv("SHELL", join(directory, "missing-shell"));
		await expect(resolveShellPath({ platform: "darwin" })).resolves.toBeUndefined();
	});

	it("falls back when the shell hangs and ignores SIGTERM", async () => {
		useShell("trap '' TERM; exec /bin/sleep 30");

		await expect(resolveShellPath({ platform: "darwin", timeoutMs: 200 })).resolves.toBeUndefined();
	}, 2_000);

	it("skips shell lookup on platforms other than macOS", async () => {
		useShell(`export PATH="${loginPath}"; /bin/sh -c "$2"`);
		await expect(resolveShellPath({ platform: "linux" })).resolves.toBeUndefined();
	});
});
