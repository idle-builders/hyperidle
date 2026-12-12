import { spawn } from "node:child_process";
import { createLogger, type Logger } from "@hyperidle/diagnostics";

// @lore: git token injection — GIT_CONFIG_COUNT/KEY_n/VALUE_n only; argv/URL leaks to ps/logs
interface GitConfigInjection {
	/** git config key, e.g. `http.https://github.com/.extraHeader` */
	key: string;
	/** git config value, e.g. `Authorization: Basic <base64>` */
	value: string;
}

interface GitRunner {
	/** Stage paths. When `paths` is empty the runner passes `-A`. */
	add(paths: readonly string[]): Promise<void>;
	/** Commit with an explicit author identity. Returns the new HEAD sha. */
	commit(message: string, authorName: string, authorEmail: string): Promise<string>;
	/** True when index == HEAD (equivalent to `git diff --cached --quiet HEAD`). */
	diffCached(): Promise<boolean>;
	/** True when `cwd` is inside a git worktree. Never throws. */
	revParseIsInsideWorkTree(): Promise<boolean>;
	/** List tracked files as relative paths (`git ls-files`). */
	lsFiles(): Promise<readonly string[]>;
	/**
	 * Probe a remote's refs WITHOUT cloning. Reachability check.
	 * exit 0 → { reachable: true }; non-zero → { reachable: false, reason }.
	 * Token injected via GIT_CONFIG_COUNT/KEY_n/VALUE_n env — NEVER in URL or argv.
	 *
	 * @lore: lsRemote — non-zero exit is data (unreachable), not exception; never throws; token-shape stderr redacted
	 */
	lsRemote(
		url: string,
		opts?: { tokenConfig?: GitConfigInjection },
	): Promise<{ reachable: boolean; reason?: string }>;
	/**
	 * Shallow clone a remote URL into the runner's cwd. Token injected via GIT_CONFIG_COUNT/KEY_n/VALUE_n — never in URL or argv.
	 * @lore: clone — clones into cwd (`.`), not a subdirectory; agent sees repo root at sandboxPath
	 */
	clone(
		url: string,
		branch: string,
		opts?: { depth?: number; tokenConfig?: GitConfigInjection },
	): Promise<void>;
	/**
	 * @lore: bundle — named-ref bundles are shallow-safe (git ≥2.2); ref must be full refspec for unambiguous unbundling
	 */
	bundle(bundlePath: string, ref: string): Promise<void>;
	/**
	 * @lore: worktreeAdd — git refuses two worktrees on same branch; createBranch=true creates new branch from HEAD; always use unique names
	 */
	worktreeAdd(
		worktreePath: string,
		branch: string,
		opts?: { createBranch?: boolean },
	): Promise<void>;
	worktreeRemove(worktreePath: string, opts?: { force?: boolean }): Promise<void>;
	/**
	 * True when the branch has commits that are not reachable from any other ref
	 * in the repository. Returns false when the branch does not exist.
	 *
	 * @lore: branchHasUniqueCommits — `--exclude=refs/heads/<branch> --all` isolates commits
	 *   reachable only from this branch; a fresh agent branch with no work reads count=0
	 */
	branchHasUniqueCommits(branch: string): Promise<boolean>;
	/**
	 * Force-delete a local branch. No-op when the branch does not exist.
	 */
	branchDelete(branch: string): Promise<void>;
	/**
	 * Restores tracked files to HEAD state in the index (unstage).
	 */
	restoreStaged(paths: readonly string[]): Promise<void>;
}

interface SpawnResult {
	stdout: string;
	stderr: string;
	exitCode: number;
}

const DEFAULT_LOCAL_MS = 5_000;
const DEFAULT_PUSH_MS = 30_000;
const DEFAULT_WORKTREE_MS = 120_000;

function redactArg(arg: string): string {
	if (/^(https?|ssh|git|file):\/\//i.test(arg)) {
		try {
			const u = new URL(arg);
			if (u.username || u.password) {
				u.username = "";
				u.password = "";
				return u.toString();
			}
		} catch {
			// fall through
		}
	}
	return arg.replace(/gh[pousr]_[A-Za-z0-9]{20,}/g, "[REDACTED]");
}

function redactArgs(args: readonly string[]): string[] {
	return args.map(redactArg);
}

// @lore: buildGitEnv — inheriting process.env exposes secrets to child git; use minimal allowlist + hardening vars only
function buildGitEnv(extraConfigs?: readonly GitConfigInjection[]): Record<string, string> {
	const allowed = [
		"PATH",
		"HOME",
		"USER",
		"LOGNAME",
		"LANG",
		"LC_ALL",
		"LC_CTYPE",
		"TZ",
		"TMPDIR",
		"SSH_AUTH_SOCK",
		"SSH_AGENT_PID",
	];
	const env: Record<string, string> = {};
	for (const k of allowed) {
		const v = process.env[k];
		if (typeof v === "string" && v.length > 0) env[k] = v;
	}
	env.GIT_TERMINAL_PROMPT = "0";
	env.GIT_ASKPASS = "/bin/false";
	env.GIT_OPTIONAL_LOCKS = "0";
	env.GIT_CONFIG_NOSYSTEM = "1";
	env.GIT_CONFIG_GLOBAL = "/dev/null";
	if (extraConfigs && extraConfigs.length > 0) {
		env.GIT_CONFIG_COUNT = String(extraConfigs.length);
		for (let i = 0; i < extraConfigs.length; i++) {
			const cfg = extraConfigs[i];
			if (cfg) {
				env[`GIT_CONFIG_KEY_${i}`] = cfg.key;
				env[`GIT_CONFIG_VALUE_${i}`] = cfg.value;
			}
		}
	}
	return env;
}

function spawnGit(
	args: readonly string[],
	cwd: string,
	timeoutMs: number,
	logger: Logger,
	extraEnv?: Record<string, string>,
): Promise<SpawnResult> {
	logger.info("git spawn", { args: redactArgs(args), cwd, timeoutMs });
	return new Promise<SpawnResult>((resolve) => {
		const proc = spawn("git", args, {
			cwd,
			env: { ...buildGitEnv(), ...extraEnv },
			stdio: ["ignore", "pipe", "pipe"],
		});
		let stdout = "";
		let stderr = "";
		proc.stdout?.setEncoding("utf-8");
		proc.stderr?.setEncoding("utf-8");
		proc.stdout?.on("data", (chunk: string) => {
			stdout += chunk;
		});
		proc.stderr?.on("data", (chunk: string) => {
			stderr += chunk;
		});
		let killed = false;
		const timer = setTimeout(() => {
			killed = true;
			proc.kill("SIGTERM");
			setTimeout(() => {
				try {
					proc.kill("SIGKILL");
				} catch {
					/* gone */
				}
			}, 500);
		}, timeoutMs);
		proc.on("error", (err) => {
			clearTimeout(timer);
			resolve({ stdout, stderr: stderr + String(err), exitCode: -1 });
		});
		proc.on("close", (code) => {
			clearTimeout(timer);
			const exit = typeof code === "number" ? code : killed ? -2 : -1;
			resolve({ stdout, stderr, exitCode: exit });
		});
	});
}

export function createGitRunner(repoPath: string): GitRunner {
	const logger = createLogger({ pkg: "git-runner" });
	const localMs = DEFAULT_LOCAL_MS;
	const longLocalMs = DEFAULT_WORKTREE_MS;
	const pushMs = DEFAULT_PUSH_MS;

	function run(
		args: readonly string[],
		timeoutMs: number,
		extraEnv?: Record<string, string>,
	): Promise<SpawnResult> {
		return spawnGit(args, repoPath, timeoutMs, logger, extraEnv);
	}

	async function runExpectOk(args: readonly string[], timeoutMs: number): Promise<SpawnResult> {
		const result = await run(args, timeoutMs);
		if (result.exitCode !== 0) {
			const tail = result.stderr.trim() || result.stdout.trim();
			throw new Error(
				`git ${redactArgs(args).join(" ")} failed (${result.exitCode}): ${redactArg(tail)}`,
			);
		}
		return result;
	}

	return {
		async add(paths: readonly string[]): Promise<void> {
			const args = paths.length === 0 ? ["add", "-A"] : ["add", "--", ...paths];
			await runExpectOk(args, localMs);
		},
		async commit(message: string, authorName: string, authorEmail: string): Promise<string> {
			await runExpectOk(
				[
					"-c",
					`user.name=${authorName}`,
					"-c",
					`user.email=${authorEmail}`,
					"commit",
					"-m",
					message,
				],
				localMs,
			);
			const head = await runExpectOk(["rev-parse", "HEAD"], localMs);
			return head.stdout.trim();
		},
		async diffCached(): Promise<boolean> {
			const hasHead = await run(["rev-parse", "--verify", "HEAD"], localMs);
			if (hasHead.exitCode !== 0) {
				const ls = await run(["ls-files", "--cached"], localMs);
				return ls.exitCode === 0 && ls.stdout.trim().length === 0;
			}
			const result = await run(["diff", "--cached", "--quiet", "HEAD"], localMs);
			return result.exitCode === 0;
		},
		async revParseIsInsideWorkTree(): Promise<boolean> {
			const result = await run(["rev-parse", "--is-inside-work-tree"], localMs);
			return result.exitCode === 0 && result.stdout.trim() === "true";
		},
		async lsFiles(): Promise<readonly string[]> {
			const r = await runExpectOk(["ls-files", "-z"], localMs);
			if (r.stdout.length === 0) return [];
			return r.stdout.split("\0").filter((p) => p.length > 0);
		},
		async lsRemote(
			url: string,
			opts?: { tokenConfig?: GitConfigInjection },
		): Promise<{ reachable: boolean; reason?: string }> {
			const extraEnv: Record<string, string> = {};
			if (opts?.tokenConfig) {
				extraEnv.GIT_CONFIG_COUNT = "1";
				extraEnv.GIT_CONFIG_KEY_0 = opts.tokenConfig.key;
				extraEnv.GIT_CONFIG_VALUE_0 = opts.tokenConfig.value;
			}
			try {
				const result = await run(["ls-remote", "--quiet", "--", url], pushMs, extraEnv);
				if (result.exitCode === 0) return { reachable: true };
				const raw = (result.stderr.trim() || result.stdout.trim()).slice(0, 300);
				return { reachable: false, reason: redactArg(raw) };
			} catch (err) {
				const reason = err instanceof Error ? err.message : String(err);
				return { reachable: false, reason: redactArg(reason) };
			}
		},
		async clone(
			url: string,
			branch: string,
			opts?: { depth?: number; tokenConfig?: GitConfigInjection },
		): Promise<void> {
			const args: string[] = ["clone"];
			if (opts?.depth != null) args.push("--depth", String(opts.depth));
			args.push("--single-branch", "--branch", branch, "--", url, ".");
			const extraEnv: Record<string, string> = {};
			if (opts?.tokenConfig) {
				extraEnv.GIT_CONFIG_COUNT = "1";
				extraEnv.GIT_CONFIG_KEY_0 = opts.tokenConfig.key;
				extraEnv.GIT_CONFIG_VALUE_0 = opts.tokenConfig.value;
			}
			const result = await run(args, pushMs, extraEnv);
			if (result.exitCode !== 0) {
				const tail = redactArg(result.stderr.trim() || result.stdout.trim());
				throw new Error(`git clone failed (${result.exitCode}): ${tail}`);
			}
		},
		async bundle(bundlePath: string, ref: string): Promise<void> {
			if (bundlePath.startsWith("-") || ref.startsWith("-"))
				throw new Error("git bundle: bundlePath and ref must not start with '-'");
			await runExpectOk(["bundle", "create", bundlePath, ref], longLocalMs);
		},
		async worktreeAdd(
			worktreePath: string,
			branch: string,
			opts?: { createBranch?: boolean },
		): Promise<void> {
			if (worktreePath.startsWith("-") || branch.startsWith("-"))
				throw new Error("git worktree add: args must not start with '-'");
			const args: string[] = ["worktree", "add"];
			if (opts?.createBranch) args.push("-b", branch);
			args.push("--", worktreePath);
			if (!opts?.createBranch) args.push(branch);
			// @lore: worktreeAdd — runs post-checkout hook; needs longLocalMs timeout
			await runExpectOk(args, longLocalMs);
		},
		async worktreeRemove(worktreePath: string, opts?: { force?: boolean }): Promise<void> {
			if (worktreePath.startsWith("-"))
				throw new Error("git worktree remove: path must not start with '-'");
			const args: string[] = ["worktree", "remove"];
			if (opts?.force) args.push("--force");
			args.push("--", worktreePath);
			await runExpectOk(args, longLocalMs);
		},
		async branchHasUniqueCommits(branch: string): Promise<boolean> {
			if (branch.startsWith("-")) return false;
			// @lore: branchHasUniqueCommits — `--exclude` must immediately precede `--all`;
			//   counts commits in `branch` not reachable from any other ref in the repo
			const result = await run(
				[
					"rev-list",
					"--count",
					`refs/heads/${branch}`,
					"--not",
					`--exclude=refs/heads/${branch}`,
					"--all",
				],
				localMs,
			);
			if (result.exitCode !== 0) return false;
			return Number.parseInt(result.stdout.trim(), 10) > 0;
		},
		async branchDelete(branch: string): Promise<void> {
			if (branch.startsWith("-"))
				throw new Error("git branch delete: branch name must not start with '-'");
			const result = await run(["branch", "-D", branch], localMs);
			if (result.exitCode === 0) return;
			// Branch already gone — not an error worth surfacing.
			if (result.stderr.includes("not found")) return;
			throw new Error(
				`git branch -D ${branch} failed (${result.exitCode}): ${result.stderr.trim()}`,
			);
		},
		async restoreStaged(paths: readonly string[]): Promise<void> {
			if (paths.length === 0) return;
			for (const p of paths) {
				if (p.startsWith("-"))
					throw new Error(`git restore --staged: path must not start with '-' (got: '${p}')`);
			}
			await runExpectOk(["restore", "--staged", "--", ...paths], localMs);
		},
	};
}

export type { GitConfigInjection, GitRunner };
