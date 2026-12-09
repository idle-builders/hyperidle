/**
 * Runs work side by side: runs of one owner share the owner's space and each task part gets its
 * own worktree and branch; a named agent works several tasks at once; one thread still takes one
 * turn at a time. Real server and runner over HTTP; only the program is scripted.
 */

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import { giveUserKey } from "@hyperidle/user";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import {
	bootRunnerWorld,
	makeCorePgDb,
	type RunnerWorld,
	type RunScript,
	type ScriptedRun,
} from "./agent-runner-test-support.js";

const TEAM = "team-parallel";
const PERSON = "person-parallel";
const PERSON_KEY = "person-parallel-key";
const BUILDER = "agent-parallel-builder";

let tempDataDir: string;
let repoDir: string;

beforeEach(() => {
	tempDataDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-parallel-"));
	repoDir = fs.mkdtempSync(path.join(os.tmpdir(), "runner-parallel-repo-"));
});

afterEach(() => {
	vi.unstubAllEnvs();
	fs.rmSync(tempDataDir, { recursive: true, force: true });
	fs.rmSync(repoDir, { recursive: true, force: true });
});

function git(cwd: string, ...args: string[]): string {
	return execFileSync(
		"git",
		["-c", "user.name=Test", "-c", "user.email=test@example.com", ...args],
		{ cwd, encoding: "utf8" },
	).trim();
}

async function seed(db: HyperIdleDb): Promise<void> {
	const at = new Date(Date.now() - 60_000).toISOString();
	await db.insert(teams).values({ id: TEAM, name: "Parallel", createdAt: at });
	await db.insert(users).values([
		{ id: PERSON, kind: "human", name: "Pat", role: "founder", status: "active", createdAt: at },
		{
			id: BUILDER,
			kind: "ai",
			name: "Builder",
			role: "builder",
			status: "active",
			ownerUserId: PERSON,
			createdAt: at,
		},
	]);
	await db.insert(userTeams).values([
		{ userId: PERSON, teamId: TEAM },
		{ userId: BUILDER, teamId: TEAM },
	]);
	await giveUserKey(db, PERSON, PERSON_KEY);
}

async function withWorld(
	script: RunScript,
	body: (world: RunnerWorld) => Promise<void>,
): Promise<void> {
	const dbHandle = await makeCorePgDb(tempDataDir);
	try {
		await seed(dbHandle.db);
		const world = await bootRunnerWorld(dbHandle.db, PERSON_KEY, script, tempDataDir);
		try {
			await body(world);
		} finally {
			await world.stop();
		}
	} finally {
		await dbHandle.close();
	}
}

async function asPerson<O>(world: RunnerWorld, action: string, input: unknown): Promise<O> {
	const result = await world.door.call<O>(PERSON_KEY, action, input);
	if (!result.ok) throw new Error(`${action}: ${JSON.stringify(result.problems)}`);
	return result.data;
}

async function waitFor<T>(what: string, probe: () => T | undefined): Promise<T> {
	const deadline = Date.now() + 15_000;
	for (;;) {
		const found = probe();
		if (found !== undefined) return found;
		if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
		await new Promise((resolve) => setTimeout(resolve, 25));
	}
}

/** Runs that wait for each other: each one ends only once `size` runs are live at the same time. */
function meetingOf(size: number, timeoutMs = 8_000) {
	const live: ScriptedRun[] = [];
	let everyoneIn!: () => void;
	const met = new Promise<void>((resolve) => {
		everyoneIn = resolve;
	});
	return {
		/** Whether this run saw the others live alongside it. */
		async join(run: ScriptedRun): Promise<boolean> {
			live.push(run);
			if (live.length === size) everyoneIn();
			return Promise.race([
				met.then(() => true),
				new Promise<boolean>((resolve) => setTimeout(() => resolve(false), timeoutMs)),
			]);
		},
	};
}

describe("runs side by side", () => {
	test("two runs on two parts of one task edit the same repo at once, each on its own branch", async () => {
		git(repoDir, "init", "--quiet", "--initial-branch=main");
		fs.writeFileSync(path.join(repoDir, "notes.txt"), "start\n");
		git(repoDir, "add", "notes.txt");
		git(repoDir, "commit", "--quiet", "-m", "start");
		const mainBefore = git(repoDir, "rev-parse", "main");

		const meeting = meetingOf(2);
		const done: { together: boolean; committed: boolean }[] = [];
		const script: RunScript = async (run) => {
			const together = await meeting.join(run);
			const checkout = path.join(run.sandboxPath, "repo");
			const committed = fs.existsSync(path.join(checkout, ".git"));
			if (committed) {
				fs.writeFileSync(path.join(checkout, "notes.txt"), `written by ${run.sessionId}\n`);
				git(checkout, "commit", "--quiet", "-am", `run ${run.sessionId}`);
			}
			done.push({ together, committed });
		};

		await withWorld(script, async (world) => {
			const spacesDir = process.env.HYPERIDLE_SPACES_DIR;
			if (!spacesDir) throw new Error("the world sets no spaces folder");
			const ownerSpace = path.join(spacesDir, "Claude-for-Pat");
			fs.mkdirSync(ownerSpace, { recursive: true });
			fs.symlinkSync(repoDir, path.join(ownerSpace, "repo"));

			const parent = await asPerson<{ task: { id: string } }>(world, "edit_task", {
				title: "Two changes",
				teamId: TEAM,
			});
			const parts: string[] = [];
			for (const title of ["Part A", "Part B"]) {
				const part = await asPerson<{ task: { id: string } }>(world, "edit_task", {
					parentTaskId: parent.task.id,
					title,
					state: "accepted",
					startRun: true,
				});
				parts.push(part.task.id);
			}
			await world.runner.start();

			await waitFor("both runs to finish", () => (done.length === 2 ? done : undefined));
			expect(done).toEqual([
				{ together: true, committed: true },
				{ together: true, committed: true },
			]);
			const branches = git(repoDir, "branch", "--list", "agent/*", "--format=%(refname:short)")
				.split("\n")
				.sort();
			expect(branches).toEqual(parts.map((id) => `agent/Claude-for-Pat/tasks/${id}`).sort());
			const written = branches.map((branch) => git(repoDir, "show", `${branch}:notes.txt`));
			expect(new Set(written).size).toBe(2);
			expect(git(repoDir, "rev-parse", "main")).toBe(mainBefore);
		});
	}, 40_000);

	test("one named agent works two tasks at once", async () => {
		const meeting = meetingOf(2);
		const together: boolean[] = [];
		const script: RunScript = async (run) => {
			together.push(await meeting.join(run));
		};

		await withWorld(script, async (world) => {
			for (const title of ["First task", "Second task"]) {
				await asPerson(world, "edit_task", {
					title,
					teamId: TEAM,
					ownerAgentId: BUILDER,
					state: "accepted",
				});
			}
			await world.runner.start();

			await waitFor("both runs to finish", () => (together.length === 2 ? together : undefined));
			expect(together).toEqual([true, true]);
		});
	}, 40_000);

	test("two turns in one thread run one after the other", async () => {
		let releaseFirst!: () => void;
		const firstHeld = new Promise<void>((resolve) => {
			releaseFirst = resolve;
		});
		const script: RunScript = async (run) => {
			if (run.index === 0) await firstHeld;
		};

		await withWorld(script, async (world) => {
			await world.runner.start();
			const sent = await asPerson<{ thread: { id: string } }>(world, "send_message", {
				recipients: [BUILDER],
				text: "first",
			});
			await waitFor("the first turn", () => (world.runs.length === 1 ? true : undefined));
			await asPerson(world, "send_message", { threadId: sent.thread.id, text: "second" });

			try {
				await new Promise((resolve) => setTimeout(resolve, 600));
				expect(world.runs).toHaveLength(1);
			} finally {
				releaseFirst();
			}
			await waitFor("the second turn", () => (world.runs.length === 2 ? true : undefined));
		});
	}, 40_000);
});
