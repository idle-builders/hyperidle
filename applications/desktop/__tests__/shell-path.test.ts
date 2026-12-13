import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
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
	it("runs the shell as interactive login (-ilc) so rc-only PATH entries like ~/.local/bin are found", async () => {
		useShell(`
			[ "$1" = "-ilc" ] || exit 1
			[ "$PATH" = "${finderPath}" ] || exit 1
			export PATH="${loginPath}:$PATH"
			echo "Starting shell"
			/bin/sh -c "$2"
			echo "Leaving shell"
		`);

		await expect(resolveShellPath({ platform: "darwin", fallbackDirs: [] })).resolves.toBe(
			`${loginPath}:${finderPath}`,
		);
	});

	it.each([
		{ name: "exits unsuccessfully", script: "exit 1" },
		{ name: "exits before running the command", script: "echo 'Starting shell'; exit 0" },
		{ name: "exports an empty PATH", script: 'export PATH=""; /bin/sh -c "$2"' },
	])("returns undefined when the shell $name and no fallback dirs exist", async ({ script }) => {
		useShell(script);
		await expect(
			resolveShellPath({ platform: "darwin", fallbackDirs: [] }),
		).resolves.toBeUndefined();
	});

	it("returns undefined when the shell cannot be started and no fallback dirs exist", async () => {
		vi.stubEnv("SHELL", join(directory, "missing-shell"));
		await expect(
			resolveShellPath({ platform: "darwin", fallbackDirs: [] }),
		).resolves.toBeUndefined();
	});

	it("returns undefined when the shell hangs and ignores SIGTERM and no fallback dirs exist", async () => {
		useShell("trap '' TERM; exec /bin/sleep 30");
		await expect(
			resolveShellPath({ platform: "darwin", timeoutMs: 200, fallbackDirs: [] }),
		).resolves.toBeUndefined();
	}, 2_000);

	it("skips shell lookup on platforms other than macOS", async () => {
		useShell(`export PATH="${loginPath}"; /bin/sh -c "$2"`);
		await expect(
			resolveShellPath({ platform: "linux", fallbackDirs: [directory] }),
		).resolves.toBeUndefined();
	});

	it("appends only existing directories when the shell fails", async () => {
		useShell("exit 1");
		const fallbackA = join(directory, "fallback-a");
		const fallbackB = join(directory, "fallback-b");
		mkdirSync(fallbackA);
		mkdirSync(fallbackB);
		const file = join(directory, "file");
		writeFileSync(file, "");

		await expect(
			resolveShellPath({
				platform: "darwin",
				fallbackDirs: [fallbackA, join(directory, "missing"), file, fallbackB],
			}),
		).resolves.toBe(`${finderPath}:${fallbackA}:${fallbackB}`);
	});

	it("appends fallback dirs not already in the shell PATH", async () => {
		const extra = join(directory, "extra-bin");
		mkdirSync(extra);
		useShell(`
			export PATH="${loginPath}:$PATH"
			/bin/sh -c "$2"
		`);

		await expect(resolveShellPath({ platform: "darwin", fallbackDirs: [extra] })).resolves.toBe(
			`${loginPath}:${finderPath}:${extra}`,
		);
	});

	it("does not duplicate dirs already in the shell PATH", async () => {
		const alreadyIn = join(directory, "already-bin");
		mkdirSync(alreadyIn);
		useShell(`
			export PATH="${alreadyIn}:$PATH"
			/bin/sh -c "$2"
		`);

		await expect(resolveShellPath({ platform: "darwin", fallbackDirs: [alreadyIn] })).resolves.toBe(
			`${alreadyIn}:${finderPath}`,
		);
	});
});
