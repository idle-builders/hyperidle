/**
 * Parent auto-completion cascade with the doneWhen review fork.
 * Uses real policy deps (the same composition as lifecycle-propagation.integration.test.ts).
 */

import { type HyperIdleDb, tasks, teams, threads, users } from "@hyperidle/db";
import type { TaskState } from "@hyperidle/domain-model";
import { objectEvent } from "@hyperidle/event-bus";
import { and, eq } from "drizzle-orm";
import { describe, expect, vi } from "vitest";
import { startDomainServices } from "../__testing__/start-domain-services.js";
import { test } from "../__testing__/test-fixtures.js";

const NOW = new Date().toISOString();

async function seedTeam(db: HyperIdleDb, teamId: string): Promise<void> {
	await db.insert(teams).values({ id: teamId, name: teamId, createdAt: NOW });
	// system:propagation is the FK target for thread.initiatorId used by seedTask.
	await db
		.insert(users)
		.values({
			id: "system:propagation",
			name: "Propagation System",
			role: "system",
			status: "active",
			createdAt: NOW,
		})
		.onConflictDoNothing();
}

async function seedTask(
	db: HyperIdleDb,
	{
		id,
		teamId,
		parentTaskId,
		state,
		needsReview = false,
	}: {
		id: string;
		teamId: string;
		parentTaskId: string | null;
		state: string;
		needsReview?: boolean;
	},
): Promise<void> {
	await db.insert(threads).values({
		id: `thr-${id}`,
		hostKind: "team",
		hostId: teamId,
		initiatorId: "system:propagation",
		participants: "[]",
		lastActiveAt: NOW,
		createdAt: NOW,
	});
	const doneWhenLine = {
		id: `dw-${id}`,
		what: "Task complete",
		by: needsReview ? "review" : "check",
		state: "open",
		how: null,
	};
	await db.insert(tasks).values({
		id,
		parentTaskId,
		teamId,
		title: `Task ${id}`,
		state,
		doneWhen: JSON.stringify([doneWhenLine]),
		threadId: `thr-${id}`,
		createdAt: NOW,
		updatedAt: NOW,
	});
}

async function getTaskState(db: HyperIdleDb, id: string): Promise<string | undefined> {
	const [row] = await db.select({ state: tasks.state }).from(tasks).where(eq(tasks.id, id));
	return row?.state;
}

/** Directly write a terminal state and emit task.changed — simulates a leaf task finishing. */
async function completeTask(
	db: HyperIdleDb,
	eventBus: { emit: (event: ReturnType<typeof objectEvent>) => void },
	taskId: string,
	fromState: TaskState,
	toState: "done" | "killed",
	cascade = false,
): Promise<void> {
	const [changed] = await db
		.update(tasks)
		.set({ state: toState, updatedAt: new Date().toISOString() })
		.where(and(eq(tasks.id, taskId), eq(tasks.state, fromState)))
		.returning({ id: tasks.id });
	if (!changed) throw new Error(`Task ${taskId} was not in ${fromState}`);
	eventBus.emit(
		objectEvent(
			{
				id: `test-change-${taskId}-${Date.now()}`,
				object: "task",
				objectId: taskId,
				kind: "changed",
				actor: "system:propagation",
				before: JSON.stringify({ state: fromState }),
				after: JSON.stringify({ state: toState }),
				at: new Date().toISOString(),
			},
			cascade ? { cascade: true } : undefined,
		),
	);
}

// ─── Parent auto-completion cascade (doneWhen review fork) ───────────────────

describe("parent auto-completion cascade (doneWhen review fork)", () => {
	test("parent with no review line: all children terminal → cascade continues to root in one pass", async ({
		db,
		eventBus,
	}) => {
		const teamId = "all-done-team";
		await seedTeam(db, teamId);
		await seedTask(db, {
			id: "all-done-root",
			teamId,
			parentTaskId: null,
			state: "accepted",
			needsReview: false,
		});
		await seedTask(db, {
			id: "all-done-middle",
			teamId,
			parentTaskId: "all-done-root",
			state: "accepted",
			needsReview: false,
		});
		await seedTask(db, {
			id: "all-done-leaf",
			teamId,
			parentTaskId: "all-done-middle",
			state: "in_progress",
		});

		const unregister = startDomainServices(db, eventBus).stop;
		try {
			await completeTask(db, eventBus, "all-done-leaf", "in_progress", "done");

			await vi.waitFor(
				async () => {
					expect(await getTaskState(db, "all-done-middle")).toBe("done");
					expect(await getTaskState(db, "all-done-root")).toBe("done");
				},
				{ timeout: 5000 },
			);
		} finally {
			unregister();
		}
	});

	test("parent with review line in doneWhen: all children terminal → parent stays, cascade stops", async ({
		db,
		eventBus,
	}) => {
		const teamId = "review-team";
		await seedTeam(db, teamId);
		await seedTask(db, {
			id: "review-root",
			teamId,
			parentTaskId: null,
			state: "accepted",
			needsReview: false,
		});
		await seedTask(db, {
			id: "review-middle",
			teamId,
			parentTaskId: "review-root",
			state: "accepted",
			needsReview: true,
		});
		await seedTask(db, {
			id: "review-leaf",
			teamId,
			parentTaskId: "review-middle",
			state: "in_progress",
		});

		const unregister = startDomainServices(db, eventBus).stop;
		try {
			await completeTask(db, eventBus, "review-leaf", "in_progress", "done");

			// Settle — middle must NOT have moved (review card does it).
			await new Promise((r) => setTimeout(r, 300));
			expect(await getTaskState(db, "review-middle")).toBe("accepted");
			expect(await getTaskState(db, "review-root")).toBe("accepted");
		} finally {
			unregister();
		}
	});

	test("mixed done+killed children count as all-terminal → parent advances", async ({
		db,
		eventBus,
	}) => {
		const teamId = "mixed-team";
		await seedTeam(db, teamId);
		await seedTask(db, {
			id: "mixed-root",
			teamId,
			parentTaskId: null,
			state: "accepted",
			needsReview: false,
		});
		await seedTask(db, {
			id: "mixed-child-a",
			teamId,
			parentTaskId: "mixed-root",
			state: "killed",
		});
		await seedTask(db, {
			id: "mixed-child-b",
			teamId,
			parentTaskId: "mixed-root",
			state: "in_progress",
		});

		const unregister = startDomainServices(db, eventBus).stop;
		try {
			await completeTask(db, eventBus, "mixed-child-b", "in_progress", "done");

			await vi.waitFor(
				async () => {
					expect(await getTaskState(db, "mixed-root")).toBe("done");
				},
				{ timeout: 5000 },
			);
		} finally {
			unregister();
		}
	});

	test("one live child → parent does NOT advance", async ({ db, eventBus }) => {
		const teamId = "one-live-team";
		await seedTeam(db, teamId);
		await seedTask(db, {
			id: "one-live-root",
			teamId,
			parentTaskId: null,
			state: "accepted",
			needsReview: false,
		});
		await seedTask(db, {
			id: "one-live-child-a",
			teamId,
			parentTaskId: "one-live-root",
			state: "in_progress",
		});
		await seedTask(db, {
			id: "one-live-child-b",
			teamId,
			parentTaskId: "one-live-root",
			state: "in_progress",
		});

		const unregister = startDomainServices(db, eventBus).stop;
		try {
			await completeTask(db, eventBus, "one-live-child-a", "in_progress", "done");

			// Settle — root must still be accepted since child-b is still active.
			await new Promise((r) => setTimeout(r, 200));
			expect(await getTaskState(db, "one-live-root")).toBe("accepted");
		} finally {
			unregister();
		}
	});
});

// ─── Kill cascade must not run the completion cascade ────────────────────────

describe("a cascade kill does not advance ancestors", () => {
	test("a kill marked as cascade does not advance the parent", async ({ db, eventBus }) => {
		const teamId = "ct";
		await seedTeam(db, teamId);
		await seedTask(db, { id: "c-root", teamId, parentTaskId: null, state: "in_progress" });
		await seedTask(db, { id: "c-child", teamId, parentTaskId: "c-root", state: "in_progress" });

		const unsub = startDomainServices(db, eventBus).stop;
		try {
			await completeTask(db, eventBus, "c-child", "in_progress", "killed", true);
			// NOT vi.waitFor: asserting "still in_progress" must give the handler
			// real time to do the wrong thing before we assert it did not.
			await new Promise((r) => setTimeout(r, 400));
			const [root] = await db.select().from(tasks).where(eq(tasks.id, "c-root")).limit(1);
			expect(root?.state).toBe("in_progress");
			expect(root?.completedAt).toBeNull();
		} finally {
			unsub();
		}
	});

	/**
	 * The suppression is scoped to the cascade flag only — an ordinary kill of
	 * the last live child still advances the parent.
	 */
	test("an ordinary kill of the last child still advances the parent", async ({ db, eventBus }) => {
		const teamId = "ot";
		await seedTeam(db, teamId);
		await seedTask(db, { id: "o-root", teamId, parentTaskId: null, state: "in_progress" });
		await seedTask(db, { id: "o-child", teamId, parentTaskId: "o-root", state: "in_progress" });

		const unsub = startDomainServices(db, eventBus).stop;
		try {
			await completeTask(db, eventBus, "o-child", "in_progress", "killed");
			await vi.waitFor(async () => {
				const [root] = await db.select().from(tasks).where(eq(tasks.id, "o-root")).limit(1);
				expect(root?.state).toBe("done");
			});
		} finally {
			unsub();
		}
	});
});
