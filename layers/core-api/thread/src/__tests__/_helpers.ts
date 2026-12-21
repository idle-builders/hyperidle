/**
 * Shared setup for the thread module's integration tests — row seeders,
 * `ctxFor`/`actionFor`, and `threadDeps`, reused across the suites here
 * instead of each file keeping its own copy. Mirrors
 * `document/src/__tests__/_helpers.ts`'s own shape: real queries against the
 * real tables for every port thread-actions.ts owns the shape of, fakes only
 * for the ports that reach a sibling module thread never depends on
 * directly (`searchDocuments`, the two agent-orchestration recorders, the
 * review-gate link) — those effects belong to the layer that composes
 * thread with that module, not to this one.
 */
import {
	changes,
	type HyperIdleDb,
	type NewChange,
	tasks,
	teams,
	threads,
	type User,
	users,
	userTeams,
	type WriteExecutor,
} from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { and, eq, inArray } from "drizzle-orm";
import { vi } from "vitest";
import type { Action } from "../action-types.js";
import type { ThreadActionsDeps } from "../thread-actions.js";

export function ctxFor(
	db: HyperIdleDb,
	actor: string,
	opts: {
		eventBus?: EventBus;
		now?: string;
		caller?: { sessionId: string; taskId: string | null; threadId: string | null };
	} = {},
) {
	return {
		actor,
		db,
		eventBus: opts.eventBus ?? new EventBus(),
		now: opts.now ?? new Date().toISOString(),
		...(opts.caller ? { caller: opts.caller } : {}),
	};
}

export function actionFor<I, O>(actions: readonly Action[], name: string): Action<I, O> {
	const found = actions.find((a) => a.declaration.name === name);
	if (!found) throw new Error(`no "${name}" action in the bag`);
	return found as unknown as Action<I, O>;
}

/** `changes.actor` FKs to `users` — every seeded team gets this real row. */
export const FOUNDER_ID = "u-founder";

export async function seedTeam(db: HyperIdleDb, teamId: string): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(teams).values({ id: teamId, name: teamId, createdAt: now });
	await db
		.insert(users)
		.values([
			{
				id: FOUNDER_ID,
				kind: "human",
				name: "Founder",
				role: "founder",
				status: "active",
				createdAt: now,
			},
			{
				id: "system:propagation",
				name: "Propagation System",
				role: "system",
				status: "active",
				createdAt: now,
			},
		])
		.onConflictDoNothing();
}

export async function seedHuman(db: HyperIdleDb, id: string, teamId?: string): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(users).values({
		id,
		kind: "human",
		name: id,
		role: "member",
		status: "active",
		createdAt: now,
	});
	if (teamId) await db.insert(userTeams).values({ userId: id, teamId });
}

export async function seedAgent(db: HyperIdleDb, agentId: string, teamId?: string): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(users).values({
		id: agentId,
		kind: "ai",
		name: agentId,
		role: "builder",
		status: "active",
		createdAt: now,
	});
	if (teamId) await db.insert(userTeams).values({ userId: agentId, teamId });
}

/** A user row with every team they are in, read off the real tables. */
async function withTeams(
	exec: WriteExecutor,
	row: User | undefined,
): Promise<(User & { teamIds: string[] }) | undefined> {
	if (!row) return undefined;
	const memberships = await exec.select().from(userTeams).where(eq(userTeams.userId, row.id));
	return { ...row, teamIds: memberships.map((m) => m.teamId) };
}

export async function seedThreadRow(
	db: HyperIdleDb,
	id: string,
	opts: {
		hostKind: string;
		hostId: string;
		initiatorId: string;
		members: readonly string[];
		resolvedAt?: string | null;
		deletedAt?: string | null;
		title?: string | null;
		lastActiveAt?: string;
	},
): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(threads).values({
		id,
		hostKind: opts.hostKind,
		hostId: opts.hostId,
		initiatorId: opts.initiatorId,
		participants: JSON.stringify(opts.members),
		pinned: false,
		resolvedAt: opts.resolvedAt ?? null,
		deletedAt: opts.deletedAt ?? null,
		title: opts.title ?? null,
		lastActiveAt: opts.lastActiveAt ?? now,
		createdAt: now,
	});
}

export async function seedTaskWithThread(
	db: HyperIdleDb,
	taskId: string,
	teamId: string,
	opts?: { ownerAgentId?: string },
): Promise<string> {
	const now = new Date().toISOString();
	const threadId = `thr-${taskId}`;
	await seedThreadRow(db, threadId, {
		hostKind: "team",
		hostId: teamId,
		initiatorId: "system:propagation",
		members: opts?.ownerAgentId ? [opts.ownerAgentId] : [],
	});
	await db.insert(tasks).values({
		id: taskId,
		parentTaskId: null,
		teamId,
		title: taskId,
		state: "in_progress",
		threadId,
		ownerAgentId: opts?.ownerAgentId ?? null,
		createdAt: now,
		updatedAt: now,
	});
	return threadId;
}

export async function readThreadMembers(db: HyperIdleDb, id: string): Promise<string[]> {
	const [row] = await db.select().from(threads).where(eq(threads.id, id));
	return row ? (JSON.parse(row.participants) as string[]) : [];
}

export function readChanges(db: HyperIdleDb, threadId: string) {
	return db.select().from(changes).where(eq(changes.objectId, threadId));
}

/**
 * Real queries against the real `users`/`teams`/`changes` tables — never a
 * stub of the membership/ownership reads thread-actions.ts's own rules
 * branch on. `searchDocuments` is the one genuinely external crossing (the
 * ONE door onto `document`, per thread-actions.ts's own deps comment) and
 * the two recorders/the review-gate link are agent-orchestration's, not
 * thread's — all faked per test via `overrides`.
 */
export function threadDeps(overrides: Partial<ThreadActionsDeps> = {}): ThreadActionsDeps {
	return {
		readableDocumentIds: async () => new Set(),
		changes: {
			appendChange: async (exec, row) => {
				await exec.insert(changes).values(row as NewChange);
			},
		},
		users: {
			getUserById: async (exec, id) =>
				withTeams(exec, (await exec.select().from(users).where(eq(users.id, id)))[0]),
			listByIds: async (exec, ids) =>
				ids.length
					? exec
							.select()
							.from(users)
							.where(inArray(users.id, [...ids]))
					: [],
			listEveryone: async (exec) => exec.select().from(users),
			// The moved tests seed at most one human, so any consistent pick
			// answers the agent-fallback case without the production tie-break
			// ladder (compose.ts's own soleHumanForAgent owns that rule).
			soleHumanForAgent: async (exec, agentId) => {
				const agentTeams = await exec.select().from(userTeams).where(eq(userTeams.userId, agentId));
				const teamIds = agentTeams.map((m) => m.teamId);
				const sameTeam = teamIds.length
					? (
							await exec
								.select({ id: userTeams.userId })
								.from(userTeams)
								.where(inArray(userTeams.teamId, teamIds))
						).map((r) => r.id)
					: [];
				const scope = sameTeam.length
					? and(eq(users.kind, "human"), inArray(users.id, sameTeam))
					: eq(users.kind, "human");
				const [human] = await exec.select().from(users).where(scope);
				return human;
			},
			// @lore: fakes for cross-module ports — real createRun is composed at layers/core-api/src
			createRun: vi.fn(async () => undefined),
			retireRun: vi.fn(async () => false),
		},
		searchDocuments: async () => ({ ok: true, data: [] }),
		org: {
			getTeam: async (exec, q) => (await exec.select().from(teams).where(eq(teams.id, q.id)))[0],
		},
		taskTitles: async () => new Map(),
		inbox: { tellAgent: vi.fn(async () => true) },
		// @lore: no-op here; cross-module task-state effect is tested in layers/core-api/src/__tests__/
		moveTaskToReview: async () => undefined,
		withdrawReview: async () => undefined,
		settleTaskAfterVerdict: async (_taskId, _decision, tellAsker) => tellAsker(),
		...overrides,
	};
}
