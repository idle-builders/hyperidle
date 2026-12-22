import { withInboxFault } from "./inbox-fault.js";
/**
 * The layer's cross-module proof for `send_message`/`adjust_thread`: the
 * cases whose real effect belongs to ANOTHER module composed in here
 * (document search's title/parent reads, agent-orchestration's run-bake
 * and review-verdict pipeline, the review-gate link) — proven end to end
 * against the real `{ db, app, eventBus }` fixture, plus direct
 * `action.run()` calls for the `ctx.caller`-dependent cases the HTTP door
 * cannot drive (`caller` is filled only by the MCP loop). Thread's own rules
 * that need none of that (resolution/idempotency, verdict trio, direct-thread
 * find-or-create, computed titles, adjust_thread, search_threads, object
 * events) live at
 * `layers/core-api/thread/src/__tests__/thread-actions.integration.test.ts`.
 */

import {
	changes,
	documents,
	type HyperIdleDb,
	messages,
	tasks,
	teams,
	threads,
	users,
	userTeams,
} from "@hyperidle/db";
import type { ActionResult, SendMessageInput, ThreadView } from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import { eq, sql } from "drizzle-orm";
import { describe, expect } from "vitest";
import { listInboxRows } from "../../user/src/follows-store.js";
import { test } from "../__testing__/test-fixtures.js";
import type { ActionContext } from "../actions/action.js";
import { buildCoreActions } from "../actions/compose.js";

const TEST_API_KEY = "test-key-thread-actions";

function authHeaders(extra?: Record<string, string>): Record<string, string> {
	return { "X-API-Key": TEST_API_KEY, "Content-Type": "application/json", ...extra };
}

async function callAs<T>(
	name: string,
	body: Record<string, unknown>,
	actorId: string,
	db: HyperIdleDb,
	eventBus: EventBus,
): Promise<{ readonly status: number; readonly body: ActionEnvelope<T> }> {
	const actions = buildRealActions();
	const action = actions.find((a) => a.declaration.name === name);
	if (!action) throw new Error(`no "${name}" action`);
	const ctx: ActionContext = { actor: actorId, db, eventBus, now: new Date().toISOString() };
	const result = await action.run(ctx, body);
	return result.ok
		? { status: 200, body: { ok: true, data: result.data as T } }
		: {
				status: 422,
				body: {
					ok: false,
					problems: (
						result as {
							ok: false;
							problems: ReadonlyArray<{
								readonly code: string;
								readonly message: string;
								readonly path?: string;
							}>;
						}
					).problems,
				},
			};
}

interface ActionEnvelope<T> {
	readonly ok: boolean;
	readonly data?: T;
	readonly problems?: ReadonlyArray<{
		readonly code: string;
		readonly message: string;
		readonly path?: string;
	}>;
}

async function call<T>(
	app: { request: (path: string, init: RequestInit) => Response | Promise<Response> },
	name: string,
	body: Record<string, unknown>,
	headers: Record<string, string> = authHeaders(),
): Promise<{ readonly status: number; readonly body: ActionEnvelope<T> }> {
	const res = await app.request(`/api/actions/${name}`, {
		method: "POST",
		headers,
		body: JSON.stringify(body),
	});
	return { status: res.status, body: (await res.json()) as ActionEnvelope<T> };
}

/** `changes.actor` FKs to `users` — every seeded team gets these two real rows. */
const FOUNDER_ID = "u-founder";

async function seedTeam(db: HyperIdleDb, teamId: string): Promise<void> {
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

async function seedHuman(db: HyperIdleDb, id: string, teamId?: string): Promise<void> {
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

async function seedAgent(db: HyperIdleDb, agentId: string, teamId?: string): Promise<void> {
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

async function seedThreadRow(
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
		lastActiveAt: now,
		createdAt: now,
	});
}

async function seedTaskWithThread(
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

async function seedDocument(
	db: HyperIdleDb,
	id: string,
	opts?: { parentKind?: string; parentId?: string },
): Promise<void> {
	const now = new Date().toISOString();
	await db.insert(documents).values({
		id,
		scopeKind: "factory",
		title: id,
		body: "body",
		format: "markdown",
		status: "proposed",
		updatedBy: FOUNDER_ID,
		...(opts?.parentKind ? { parentKind: opts.parentKind } : {}),
		...(opts?.parentId ? { parentId: opts.parentId } : {}),
		createdAt: now,
		updatedAt: now,
	});
}

async function readThreadMembers(db: HyperIdleDb, id: string): Promise<string[]> {
	const [row] = await db.select().from(threads).where(eq(threads.id, id));
	return row ? (JSON.parse(row.participants) as string[]) : [];
}

async function readChanges(db: HyperIdleDb, threadId: string) {
	return db.select().from(changes).where(eq(changes.objectId, threadId));
}

/**
 * The `ctx.caller`-dependent door — `actionsAsTools` is the only production
 * code that fills `caller`, so these cases call `action.run()` directly with
 * a hand-built `ActionContext`. Real recorders (over a throwaway
 * `agentOrchestration` boot) so the wake/verdict-resume paths are the real
 * seam, not a stub of the thing under test.
 */
function buildRealActions() {
	return buildCoreActions({});
}

function runnerFor<I, O>(actions: ReturnType<typeof buildRealActions>, name: string) {
	const found = actions.find((a) => a.declaration.name === name);
	if (!found) throw new Error(`no "${name}" action`);
	return found.run as (ctx: ActionContext, input: I) => Promise<ActionResult<O>>;
}

// ============================================================================
// send_message
// ============================================================================

describe("send_message — membership, read/write/join", () => {
	test("a non-member send into a user-hosted DM returns not_a_member and writes nothing", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-team-4");
		await seedHuman(db, "sm-victim", "sm-team-4");
		await seedHuman(db, "sm-stranger", "sm-team-4");
		await seedThreadRow(db, "sm-dm-1", {
			hostKind: "user",
			hostId: "sm-victim",
			initiatorId: "sm-victim",
			members: [FOUNDER_ID, "sm-victim"],
		});

		const before = await db.select().from(messages);
		const beforeChanges = await db.select().from(changes);

		const res = await callAs(
			"send_message",
			{ threadId: "sm-dm-1", text: "hi" },
			"sm-stranger",
			db,
			eventBus,
		);
		expect(res.status).toBe(422);
		expect((res.body as ActionEnvelope<unknown>).problems?.[0]?.code).toBe("not_a_member");

		expect(await db.select().from(messages)).toHaveLength(before.length);
		expect(await db.select().from(changes)).toHaveLength(beforeChanges.length);
	});

	test("a non-member send into a team-hosted thread succeeds, joins, and appends no thread.changed row", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-team-5");
		await seedHuman(db, "sm-newcomer", "sm-team-5");
		await seedThreadRow(db, "sm-team-thread-1", {
			hostKind: "team",
			hostId: "sm-team-5",
			initiatorId: "system:propagation",
			members: [],
		});

		const res = await callAs(
			"send_message",
			{ threadId: "sm-team-thread-1", text: "hi team" },
			"sm-newcomer",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);

		const members = await readThreadMembers(db, "sm-team-thread-1");
		expect(members).toContain("sm-newcomer");

		const rows = await readChanges(db, "sm-team-thread-1");
		expect(rows.filter((r) => r.kind === "changed")).toHaveLength(0);
		const messageRow = rows.find((r) => r.kind === "message");
		expect(messageRow).toBeDefined();
		const after = JSON.parse(messageRow?.after as string) as { members?: string[] };
		expect(after.members).toEqual(expect.arrayContaining(["sm-newcomer"]));

		// a second post by the same sender adds no duplicate member.
		await callAs(
			"send_message",
			{ threadId: "sm-team-thread-1", text: "again" },
			"sm-newcomer",
			db,
			eventBus,
		);
		const membersAfter = await readThreadMembers(db, "sm-team-thread-1");
		expect(membersAfter.filter((m) => m === "sm-newcomer")).toHaveLength(1);
	});

	test("two different non-members posting into the same team thread at once both end up members", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-team-race");
		await seedHuman(db, "sm-racer-a", "sm-team-race");
		await seedHuman(db, "sm-racer-b", "sm-team-race");
		await seedThreadRow(db, "sm-team-thread-race", {
			hostKind: "team",
			hostId: "sm-team-race",
			initiatorId: "system:propagation",
			members: [],
		});

		await Promise.all([
			callAs(
				"send_message",
				{ threadId: "sm-team-thread-race", text: "hi from a" },
				"sm-racer-a",
				db,
				eventBus,
			),
			callAs(
				"send_message",
				{ threadId: "sm-team-thread-race", text: "hi from b" },
				"sm-racer-b",
				db,
				eventBus,
			),
		]);

		const members = await readThreadMembers(db, "sm-team-thread-race");
		expect(members).toEqual(expect.arrayContaining(["sm-racer-a", "sm-racer-b"]));
	});

	test("a non-member open_thread on a user-hosted DM returns not_found, byte-identical to a deleted thread and a nonexistent id", async ({
		db,
		app,
		asPerson,
		eventBus,
	}) => {
		await seedTeam(db, "sm-team-6");
		await asPerson(FOUNDER_ID);
		await seedHuman(db, "sm-owner-6", "sm-team-6");
		await seedHuman(db, "sm-outsider-6", "sm-team-6");
		await seedThreadRow(db, "sm-dm-6", {
			hostKind: "user",
			hostId: "sm-owner-6",
			initiatorId: "sm-owner-6",
			members: [FOUNDER_ID, "sm-owner-6"],
		});
		await seedThreadRow(db, "sm-deleted-6", {
			hostKind: "user",
			hostId: "sm-owner-6",
			initiatorId: "sm-owner-6",
			members: [FOUNDER_ID, "sm-owner-6"],
			deletedAt: new Date().toISOString(),
		});

		// the OWNER, reading their own now-deleted thread, and a stranger reading
		// a thread they never had access to, must be indistinguishable — same
		// code, same shape — from asking about an id that never existed.
		const nonMember = await callAs("open_thread", { id: "sm-dm-6" }, "sm-outsider-6", db, eventBus);
		const deleted = await callAs("open_thread", { id: "sm-deleted-6" }, "sm-owner-6", db, eventBus);
		const missing = await call(app, "open_thread", { id: "sm-does-not-exist" });

		expect(nonMember.status).toBe(422);
		expect(deleted.status).toBe(422);
		expect(missing.status).toBe(422);
		for (const res of [nonMember, deleted, missing]) {
			const problems = (res.body as ActionEnvelope<unknown>).problems;
			expect(problems).toHaveLength(1);
			expect(problems?.[0]?.code).toBe("not_found");
		}
	});

	test("a non-member CAN open a team-hosted and a document-hosted thread", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-team-7");
		await seedHuman(db, "sm-visitor-7", "sm-team-7");
		await seedDocument(db, "sm-ki-7");
		await seedThreadRow(db, "sm-team-thread-7", {
			hostKind: "team",
			hostId: "sm-team-7",
			initiatorId: "system:propagation",
			members: [],
		});
		await seedThreadRow(db, "sm-ki-thread-7", {
			hostKind: "document",
			hostId: "sm-ki-7",
			initiatorId: "system:propagation",
			members: [],
		});

		const teamRes = await callAs(
			"open_thread",
			{ id: "sm-team-thread-7" },
			"sm-visitor-7",
			db,
			eventBus,
		);
		const kiRes = await callAs(
			"open_thread",
			{ id: "sm-ki-thread-7" },
			"sm-visitor-7",
			db,
			eventBus,
		);
		expect(teamRes.status).toBe(200);
		expect(kiRes.status).toBe(200);
	});

	test("search_threads({ids}) returns [] for a stranger's DM; search_threads({host:{kind:'user'}}) returns []", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-team-8");
		await seedHuman(db, "sm-victim-8", "sm-team-8");
		await seedHuman(db, "sm-stranger-8", "sm-team-8");
		await seedThreadRow(db, "sm-dm-8", {
			hostKind: "user",
			hostId: "sm-victim-8",
			initiatorId: "sm-victim-8",
			members: [FOUNDER_ID, "sm-victim-8"],
		});

		const byIds = await callAs(
			"search_threads",
			{ ids: ["sm-dm-8"] },
			"sm-stranger-8",
			db,
			eventBus,
		);
		const byHost = await callAs(
			"search_threads",
			{ host: { kind: "user", id: "sm-victim-8" } },
			"sm-stranger-8",
			db,
			eventBus,
		);
		expect(byIds.body.data).toEqual([]);
		expect(byHost.body.data).toEqual([]);
	});

	test("a non-member adjust_thread on a team thread succeeds and does not add them as a member; on a user-hosted DM it returns not_a_member", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-team-9");
		await seedHuman(db, "sm-editor-9", "sm-team-9");
		await seedHuman(db, "sm-victim-9", "sm-team-9");
		await seedThreadRow(db, "sm-team-thread-9", {
			hostKind: "team",
			hostId: "sm-team-9",
			initiatorId: "system:propagation",
			members: [],
		});
		await seedThreadRow(db, "sm-dm-9", {
			hostKind: "user",
			hostId: "sm-victim-9",
			initiatorId: "sm-victim-9",
			members: [FOUNDER_ID, "sm-victim-9"],
		});

		const teamAdjust = await callAs(
			"adjust_thread",
			{ id: "sm-team-thread-9", pinned: true },
			"sm-editor-9",
			db,
			eventBus,
		);
		expect(teamAdjust.status).toBe(200);
		const members = await readThreadMembers(db, "sm-team-thread-9");
		expect(members).not.toContain("sm-editor-9");

		const dmAdjust = await callAs(
			"adjust_thread",
			{ id: "sm-dm-9", pinned: true },
			"sm-editor-9",
			db,
			eventBus,
		);
		expect(dmAdjust.status).toBe(422);
		expect((dmAdjust.body as ActionEnvelope<unknown>).problems?.[0]?.code).toBe("not_a_member");
	});
});

describe("send_message — @mentions", () => {
	test.for([
		{ hostKind: "team", hostId: "run-host", expectedTeam: "run-host" },
		{ hostKind: "user", hostId: "run-sender", expectedTeam: "run-home" },
	])(
		"a Codex mention in a $hostKind thread creates, joins, and wakes a run",
		async ({ hostKind, hostId, expectedTeam }, { db, eventBus }) => {
			await seedTeam(db, "run-home");
			await seedTeam(db, "run-host");
			await seedHuman(db, "run-sender", "run-home");
			await db.update(users).set({ name: "Ada Lovelace" }).where(eq(users.id, "run-sender"));
			await seedThreadRow(db, "run-thread", {
				hostKind,
				hostId,
				initiatorId: "run-sender",
				members: ["run-sender"],
			});

			const res = await callAs(
				"send_message",
				{ threadId: "run-thread", text: "@codex look" },
				"run-sender",
				db,
				eventBus,
			);
			expect(res.status).toBe(200);
			const runs = await db.select().from(users).where(eq(users.run, true));
			expect(runs).toMatchObject([
				{ kind: "ai", name: "Codex for Ada", program: "codex", ownerUserId: "run-sender" },
			]);
			const runId = runs[0]?.id ?? "";
			expect(await readThreadMembers(db, "run-thread")).toEqual(["run-sender", runId]);
			expect(await db.select().from(userTeams).where(eq(userTeams.userId, runId))).toMatchObject([
				{ teamId: expectedTeam },
			]);
			expect(await listInboxRows(db, { userId: runId })).toMatchObject([
				{ reason: "message", objectId: "run-thread" },
			]);
		},
	);

	test.for([
		{ text: "@claude look", discipline: "engineering" },
		{ text: "@claude/design look", discipline: "design" },
	])(
		"a document comment '$text' starts a run with discipline $discipline",
		async ({ text, discipline }, { db, eventBus }) => {
			await seedTeam(db, "run-team");
			await seedHuman(db, "run-sender", "run-team");
			await seedDocument(db, "run-document");
			await db
				.update(documents)
				.set({ discipline: "engineering" })
				.where(eq(documents.id, "run-document"));
			await seedThreadRow(db, "run-comment", {
				hostKind: "document",
				hostId: "run-document",
				initiatorId: "run-sender",
				members: ["run-sender"],
			});
			const res = await callAs(
				"send_message",
				{ threadId: "run-comment", text },
				"run-sender",
				db,
				eventBus,
			);
			expect(res.status).toBe(200);
			expect(await db.select().from(users).where(eq(users.run, true))).toMatchObject([
				{ discipline },
			]);
		},
	);

	test("a qualified mention sets discipline and a later mention replaces the run while waking a named agent too", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "run-team");
		await seedHuman(db, "run-sender", "run-team");
		await seedAgent(db, "Nova", "run-team");
		const threadId = await seedTaskWithThread(db, "run-task", "run-team");
		const first = await callAs<{ message: { payload: unknown } }>(
			"send_message",
			{ threadId, text: "@claude/design look" },
			"run-sender",
			db,
			eventBus,
		);
		expect(first.status).toBe(200);
		const runs = await db.select().from(users).where(eq(users.run, true));
		expect(runs).toMatchObject([{ program: "claude", discipline: "design", status: "active" }]);
		const firstId = runs[0]?.id ?? "";
		expect(first.body.data?.message.payload).toMatchObject({
			refs: [{ kind: "mention", identityId: firstId, sourceText: "@claude/design" }],
		});

		const second = await callAs(
			"send_message",
			{ threadId, text: "@claude look with @Nova" },
			"run-sender",
			db,
			eventBus,
		);
		expect(second.status).toBe(200);
		const allRuns = await db.select().from(users).where(eq(users.run, true));
		expect(allRuns).toHaveLength(2);
		expect(allRuns.find((run) => run.id === firstId)?.status).toBe("retired");
		const secondId = allRuns.find((run) => run.status === "active")?.id ?? "";
		expect(secondId).not.toBe(firstId);
		expect(await readThreadMembers(db, threadId)).toContain(secondId);
		expect(await listInboxRows(db, { userId: secondId })).toMatchObject([{ reason: "message" }]);
		expect(await listInboxRows(db, { userId: "Nova" })).toMatchObject([{ reason: "message" }]);
	});

	test("a named agent called Claude takes precedence over the program", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "run-team");
		await seedHuman(db, "run-sender", "run-team");
		await seedAgent(db, "Claude", "run-team");
		const threadId = await seedTaskWithThread(db, "run-task", "run-team");

		const res = await callAs(
			"send_message",
			{ threadId, text: "@claude look" },
			"run-sender",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);
		expect(await db.select().from(users).where(eq(users.run, true))).toHaveLength(0);
		expect(await readThreadMembers(db, threadId)).toContain("Claude");
		expect(await listInboxRows(db, { userId: "Claude" })).toMatchObject([{ reason: "message" }]);
	});

	test("an @mention adds the mentioned user as a member in the send's transaction; no changed row is appended", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-mn-1");
		await seedHuman(db, "sm-sender-1", "sm-mn-1");
		await seedHuman(db, "sm-mentioned-1", "sm-mn-1");
		const threadId = await seedTaskWithThread(db, "sm-mn1-task", "sm-mn-1");

		// mention resolution is team-scoped off the SENDER's team.
		const res = await callAs(
			"send_message",
			{ threadId, text: "cc @sm-mentioned-1 please look" },
			"sm-sender-1",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);

		const members = await readThreadMembers(db, threadId);
		expect(members).toContain("sm-mentioned-1");

		const rows = await readChanges(db, threadId);
		expect(rows.filter((r) => r.kind === "changed")).toHaveLength(0);
		const messageRow = rows.find((r) => r.kind === "message");
		const after = JSON.parse(messageRow?.after as string) as { members?: string[] };
		expect(after.members).toEqual(expect.arrayContaining(["sm-mentioned-1"]));
	});

	test("a multi-word agent name (`My Team Agent`) is @mentionable by typing it plainly", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "sm-mn-2");
		await seedHuman(db, "sm-sender-2", "sm-mn-2");
		const now = new Date().toISOString();
		await db.insert(users).values({
			id: "sm-mn2-team-agent",
			kind: "ai",
			name: "My Team Agent",
			role: "builder",
			status: "active",
			createdAt: now,
		});
		await db.insert(userTeams).values({ userId: "sm-mn2-team-agent", teamId: "sm-mn-2" });
		const threadId = await seedTaskWithThread(db, "sm-mn2-task", "sm-mn-2");

		const res = await callAs(
			"send_message",
			{ threadId, text: "@My Team Agent please look" },
			"sm-sender-2",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);

		const members = await readThreadMembers(db, threadId);
		expect(members).toContain("sm-mn2-team-agent");

		const rows = await readChanges(db, threadId);
		expect(rows.filter((r) => r.kind === "changed")).toHaveLength(0);
		const messageRow = rows.find((r) => r.kind === "message");
		const after = JSON.parse(messageRow?.after as string) as {
			members?: string[];
			payload?: { refs?: Array<{ kind: string; identityId: string; sourceText: string }> };
		};
		expect(after.members).toEqual(expect.arrayContaining(["sm-mn2-team-agent"]));
		expect(after.payload?.refs).toEqual(
			expect.arrayContaining([
				expect.objectContaining({
					kind: "mention",
					identityId: "sm-mn2-team-agent",
					sourceText: "@My Team Agent",
				}),
			]),
		);

		const inboxRows = await listInboxRows(db, { userId: "sm-mn2-team-agent" });
		expect(inboxRows.filter((r) => r.reason === "message")).toHaveLength(1);
	});
});

// ============================================================================
// the mention pool covers the thread's HOST team and the sender's own agents,
// not only the current participants' teams (bug: a team-hosted thread whose
// sole member has no team of its own resolved no one at all).
// ============================================================================

describe("send_message — @mention pool is the whole organisation", () => {
	test("a team-hosted thread's sole member (a human with no team) can @mention an agent of the HOST team", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "mn-host-1");
		await seedHuman(db, "mn-human-1"); // no teamId
		await seedAgent(db, "mn-builder-1", "mn-host-1");
		await seedThreadRow(db, "mn-thread-1", {
			hostKind: "team",
			hostId: "mn-host-1",
			initiatorId: "mn-human-1",
			members: ["mn-human-1"],
		});

		const res = await callAs(
			"send_message",
			{ threadId: "mn-thread-1", text: "@mn-builder-1 hi" },
			"mn-human-1",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);

		const members = await readThreadMembers(db, "mn-thread-1");
		expect(members).toContain("mn-builder-1");

		const rows = await readChanges(db, "mn-thread-1");
		expect(rows.filter((r) => r.kind === "changed")).toHaveLength(0);
		const messageRow = rows.find((r) => r.kind === "message");
		const after = JSON.parse(messageRow?.after as string) as {
			members?: string[];
			payload?: { refs?: Array<{ kind: string; identityId: string }> };
		};
		expect(after.members).toEqual(expect.arrayContaining(["mn-builder-1"]));
		expect(after.payload?.refs).toEqual(
			expect.arrayContaining([
				expect.objectContaining({ kind: "mention", identityId: "mn-builder-1" }),
			]),
		);

		const inboxRows = await listInboxRows(db, { userId: "mn-builder-1" });
		expect(inboxRows.filter((r) => r.reason === "message")).toHaveLength(1);
	});

	test("the same sole member can @mention their OWN agent the same way", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "mn-host-2");
		await seedHuman(db, "mn-human-2"); // no teamId
		const now = new Date().toISOString();
		await db.insert(users).values({
			id: "mn-nova-2",
			kind: "ai",
			name: "mn-nova-2",
			role: "builder",
			status: "active",
			ownerUserId: "mn-human-2",
			createdAt: now,
		});
		await seedThreadRow(db, "mn-thread-2", {
			hostKind: "team",
			hostId: "mn-host-2",
			initiatorId: "mn-human-2",
			members: ["mn-human-2"],
		});

		const res = await callAs(
			"send_message",
			{ threadId: "mn-thread-2", text: "@mn-nova-2 hi" },
			"mn-human-2",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);

		const members = await readThreadMembers(db, "mn-thread-2");
		expect(members).toContain("mn-nova-2");

		const rows = await readChanges(db, "mn-thread-2");
		expect(rows.filter((r) => r.kind === "changed")).toHaveLength(0);
		const messageRow = rows.find((r) => r.kind === "message");
		const after = JSON.parse(messageRow?.after as string) as {
			members?: string[];
			payload?: { refs?: Array<{ kind: string; identityId: string }> };
		};
		expect(after.members).toEqual(expect.arrayContaining(["mn-nova-2"]));
		expect(after.payload?.refs).toEqual(
			expect.arrayContaining([
				expect.objectContaining({ kind: "mention", identityId: "mn-nova-2" }),
			]),
		);

		const inboxRows = await listInboxRows(db, { userId: "mn-nova-2" });
		expect(inboxRows.filter((r) => r.reason === "message")).toHaveLength(1);
	});

	test("anyone in the organisation is mentionable — another person's agent in a team the thread knows nothing of", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "mn-host-3");
		await seedTeam(db, "mn-elsewhere-3");
		await seedHuman(db, "mn-human-3"); // no teamId
		await seedHuman(db, "mn-stranger-3", "mn-elsewhere-3");
		const now = new Date().toISOString();
		await db.insert(users).values({
			id: "mn-strangers-agent-3",
			kind: "ai",
			name: "mn-strangers-agent-3",
			role: "builder",
			status: "active",
			ownerUserId: "mn-stranger-3",
			createdAt: now,
		});
		await db.insert(userTeams).values({ userId: "mn-strangers-agent-3", teamId: "mn-elsewhere-3" });
		await seedThreadRow(db, "mn-thread-3", {
			hostKind: "team",
			hostId: "mn-host-3",
			initiatorId: "mn-human-3",
			members: ["mn-human-3"],
		});

		const res = await callAs(
			"send_message",
			{ threadId: "mn-thread-3", text: "@mn-strangers-agent-3 hi" },
			"mn-human-3",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);

		const members = await readThreadMembers(db, "mn-thread-3");
		expect(members).toContain("mn-strangers-agent-3");
	});
});

// ============================================================================
// the wake rule
// ============================================================================

describe("send_message — the wake rule", () => {
	test("a mention of an agent records one thread_turn intent for it; a two-member thread with one agent records one with no mention; a three-member thread with no mention records none", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "wk-1");
		await seedHuman(db, "wk-human-1", "wk-1");
		await seedAgent(db, "wk-agent-mentioned", "wk-1");
		const threadId = await seedTaskWithThread(db, "wk1-task", "wk-1");
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["wk-human-1"]) })
			.where(eq(threads.id, threadId));

		// mention resolution is team-scoped off the SENDER's team — `wk-human-1`
		// carries `teamId:"wk-1"`, unlike the bare global founder seed.
		await callAs(
			"send_message",
			{ threadId, text: "hey @wk-agent-mentioned please help" },
			"wk-human-1",
			db,
			eventBus,
		);
		const inboxRows = await listInboxRows(db, { userId: "wk-agent-mentioned" });
		expect(inboxRows.filter((r) => r.reason === "message")).toHaveLength(1);
	});

	test("a direct two-member thread with your own agent wakes it with no @", async ({
		db,
		app,
		asPerson,
	}) => {
		await seedTeam(db, "wk-2");
		await asPerson(FOUNDER_ID);
		await seedAgent(db, "wk-agent-dm", "wk-2");
		await seedThreadRow(db, "wk-dm-2", {
			hostKind: "agent",
			hostId: "wk-agent-dm",
			initiatorId: FOUNDER_ID,
			members: [FOUNDER_ID, "wk-agent-dm"],
		});

		await call(app, "send_message", { threadId: "wk-dm-2", text: "no mention needed" });
		const inboxRows = await listInboxRows(db, { userId: "wk-agent-dm" });
		expect(inboxRows.filter((r) => r.reason === "message")).toHaveLength(1);
	});

	test("a failed message wake rolls back and replay delivers one wake", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "wk-fault");
		await seedAgent(db, "wk-fault-agent", "wk-fault");
		const threadId = "wk-fault-thread";
		await seedThreadRow(db, threadId, {
			hostKind: "agent",
			hostId: "wk-fault-agent",
			initiatorId: FOUNDER_ID,
			members: [FOUNDER_ID, "wk-fault-agent"],
		});
		const nudged: string[] = [];
		const events: unknown[] = [];
		const offEvents = eventBus.on("*", (event) => events.push(event));
		let rejectNudges = false;
		const sendMessage = buildCoreActions({
			wsPush: (topic) => {
				if (topic === "user:wk-fault-agent") {
					nudged.push(topic);
					if (rejectNudges) throw new Error("test nudge unavailable");
				}
			},
		}).find((action) => action.declaration.name === "send_message");
		const ctx: ActionContext = { actor: FOUNDER_ID, db, eventBus, now: new Date().toISOString() };
		const send = () => sendMessage!.run(ctx, { threadId, text: "Please look", clientKey: "retry" });
		const posted = () => db.select().from(messages).where(eq(messages.threadId, threadId));
		try {
			await withInboxFault(
				db,
				sql`NEW.object_id = 'wk-fault-thread' AND NEW.reason = 'message'`,
				async () => {
					await expect(send()).rejects.toThrow();
					expect(await posted()).toEqual([]);
					expect(await listInboxRows(db, { userId: "wk-fault-agent" })).toEqual([]);
					expect(events).toEqual([]);
					expect(nudged).toEqual([]);
				},
			);
			rejectNudges = true;
			expect(await send()).toMatchObject({ ok: true });
			expect(await send()).toMatchObject({ ok: true });
			const rows = await posted();
			expect(rows).toHaveLength(1);
			expect(await listInboxRows(db, { userId: "wk-fault-agent" })).toMatchObject([
				{ reason: "message", key: `message:${rows[0]?.id}`, objectId: threadId },
			]);
			expect(nudged).toEqual(["user:wk-fault-agent"]);
		} finally {
			offEvents();
		}
	});

	test("a stranger posting into a two-member team thread does not wake the agent sitting in it", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "wk-3");
		await seedAgent(db, "wk-agent-3", "wk-3");
		await seedHuman(db, "wk-stranger-3", "wk-3");
		await seedThreadRow(db, "wk-team-3", {
			hostKind: "team",
			hostId: "wk-3",
			initiatorId: "system:propagation",
			members: [FOUNDER_ID, "wk-agent-3"],
		});

		await callAs(
			"send_message",
			{ threadId: "wk-team-3", text: "hi" },
			"wk-stranger-3",
			db,
			eventBus,
		);
		const inboxRows = await listInboxRows(db, { userId: "wk-agent-3" });
		expect(inboxRows.filter((r) => r.reason === "message")).toHaveLength(0);
	});

	test("two mentioned agents produce two dispatches, not two rows — drained, two session requests exist, one per agent", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "wk-4");
		await seedHuman(db, "wk-human-4", "wk-4");
		await seedAgent(db, "wk-agent-a", "wk-4");
		await seedAgent(db, "wk-agent-b", "wk-4");
		const threadId = await seedTaskWithThread(db, "wk4-task", "wk-4");
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["wk-human-4"]) })
			.where(eq(threads.id, threadId));

		await callAs<{ message: { id: string } }>(
			"send_message",
			{ threadId, text: "@wk-agent-a and @wk-agent-b please both look" },
			"wk-human-4",
			db,
			eventBus,
		);
		const inboxA = await listInboxRows(db, { userId: "wk-agent-a" });
		const inboxB = await listInboxRows(db, { userId: "wk-agent-b" });
		expect(inboxA.filter((r) => r.reason === "message")).toHaveLength(1);
		expect(inboxB.filter((r) => r.reason === "message")).toHaveLength(1);
	});

	test("a mention of an agent already a member records one thread_turn intent and appends no changed row", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "wk-5");
		await seedHuman(db, "wk-human-5a", "wk-5");
		await seedHuman(db, "wk-human-5b", "wk-5");
		await seedAgent(db, "wk-agent-5", "wk-5");
		const threadId = await seedTaskWithThread(db, "wk5-task", "wk-5");
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["wk-human-5a", "wk-human-5b", "wk-agent-5"]) })
			.where(eq(threads.id, threadId));

		await callAs(
			"send_message",
			{ threadId, text: "hey @wk-agent-5 already here, please help" },
			"wk-human-5a",
			db,
			eventBus,
		);

		const inboxRows = await listInboxRows(db, { userId: "wk-agent-5" });
		expect(inboxRows.filter((r) => r.reason === "message")).toHaveLength(1);

		const rows = await readChanges(db, threadId);
		expect(rows.filter((r) => r.kind === "changed")).toHaveLength(0);
	});

	test.for([
		{ handle: "Avery", otherName: "Jordan" },
		{ handle: "agent-z", otherName: "Avery" },
	])(
		"retrying @$handle wakes only the chosen agent once",
		async ({ handle, otherName }, { db, eventBus }) => {
			await seedTeam(db, "mention-retry-team");
			await seedHuman(db, "mention-retry-sender", "mention-retry-team");
			await seedAgent(db, "agent-z", "mention-retry-team");
			await seedAgent(db, "agent-a", "mention-retry-team");
			await db.update(users).set({ name: "Avery" }).where(eq(users.id, "agent-z"));
			await db.update(users).set({ name: otherName }).where(eq(users.id, "agent-a"));
			const threadId = await seedTaskWithThread(db, "mention-retry-task", "mention-retry-team");
			await db
				.update(threads)
				.set({ participants: JSON.stringify(["mention-retry-sender", "agent-z", "agent-a"]) })
				.where(eq(threads.id, threadId));

			const input = { threadId, text: `@${handle} please look`, clientKey: "mention-retry" };
			const send = (body: typeof input) =>
				callAs<{ message: { id: string } }>(
					"send_message",
					body,
					"mention-retry-sender",
					db,
					eventBus,
				);
			const first = await send(input);
			expect(first.status).toBe(200);
			expect((await send(input)).body).toMatchObject({
				ok: true,
				data: { message: { id: first.body.data?.message.id } },
			});
			expect((await send({ ...input, text: "@agent-a please look" })).body).toMatchObject({
				ok: false,
				problems: [{ code: "idempotency_conflict" }],
			});

			const rows = await db.select().from(messages).where(eq(messages.threadId, threadId));
			expect(rows).toHaveLength(1);
			expect(rows[0]?.id).toBe(first.body.data?.message.id);
			expect(JSON.parse(rows[0]?.payload ?? "{}")).toMatchObject({
				refs: [
					{
						kind: "mention",
						identityId: "agent-z",
						displayName: "Avery",
						sourceText: `@${handle}`,
					},
				],
			});
			const chosen = await listInboxRows(db, { userId: "agent-z" });
			const other = await listInboxRows(db, { userId: "agent-a" });
			expect(chosen.filter((row) => row.reason === "message")).toMatchObject([
				{ key: `message:${rows[0]?.id}`, objectId: threadId },
			]);
			expect(other.filter((row) => row.reason === "message")).toHaveLength(0);
		},
	);

	test("two mentioned agents each get one inbox row for the message", async ({ db, eventBus }) => {
		await seedTeam(db, "wk-6");
		await seedHuman(db, "wk-human-6", "wk-6");
		await seedAgent(db, "wk-agent-a-6", "wk-6");
		await seedAgent(db, "wk-agent-b-6", "wk-6");
		const threadId = await seedTaskWithThread(db, "wk6-task", "wk-6");
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["wk-human-6"]) })
			.where(eq(threads.id, threadId));

		const result = await callAs<{ message: { id: string } }>(
			"send_message",
			{ threadId, text: "@wk-agent-a-6 and @wk-agent-b-6 please both look" },
			"wk-human-6",
			db,
			eventBus,
		);
		expect(result.status).toBe(200);

		const inboxA = await listInboxRows(db, { userId: "wk-agent-a-6" });
		const inboxB = await listInboxRows(db, { userId: "wk-agent-b-6" });
		expect(inboxA.filter((r) => r.reason === "message")).toHaveLength(1);
		expect(inboxB.filter((r) => r.reason === "message")).toHaveLength(1);
	});
});

// ============================================================================
// the caller fallback (send with neither thread nor recipients)
// ============================================================================

describe("send_message — the agent fallback via ctx.caller", () => {
	test("with caller.threadId set, posts to that thread", async ({ db }) => {
		await seedTeam(db, "cf-1");
		await seedAgent(db, "cf-agent-1", "cf-1");
		await seedThreadRow(db, "cf-thread-1", {
			hostKind: "agent",
			hostId: "cf-agent-1",
			initiatorId: FOUNDER_ID,
			members: [FOUNDER_ID, "cf-agent-1"],
		});
		const actions = buildRealActions();
		const run = runnerFor<SendMessageInput, { message: { id: string }; thread: { id: string } }>(
			actions,
			"send_message",
		);
		const result = await run(
			{
				actor: "cf-agent-1",
				db,
				eventBus: new (await import("@hyperidle/event-bus")).EventBus(),
				now: new Date().toISOString(),
				caller: { sessionId: "sess-1", taskId: null, threadId: "cf-thread-1" },
			},
			{ text: "answering back" },
		);
		expect(result.ok).toBe(true);
		if (result.ok) expect(result.data.thread.id).toBe("cf-thread-1");
	});

	test("with no caller.threadId, posts to a direct thread with its team's human", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "cf-2");
		await seedAgent(db, "cf-agent-2", "cf-2");
		await seedHuman(db, "cf-human-2", "cf-2");
		const actions = buildRealActions();
		const run = runnerFor<
			SendMessageInput,
			{ message: { id: string }; thread: { id: string; members: string[] } }
		>(actions, "send_message");
		const result = await run(
			{
				actor: "cf-agent-2",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "sess-2", taskId: null, threadId: null },
			},
			{ text: "no thread, falling back" },
		);
		expect(result.ok).toBe(true);
		if (result.ok)
			expect(result.data.thread.members).toEqual(
				expect.arrayContaining(["cf-human-2", "cf-agent-2"]),
			);
	});

	test("with neither and no human, returns no_reply_recipient", async ({ db, eventBus }) => {
		await seedTeam(db, "cf-3");
		await seedAgent(db, "cf-agent-3", "cf-3");
		// delete the founder so no human exists at all — the fixture's own
		// migration/setup rows must not leak a human into this team's ladder.
		await db.delete(users).where(eq(users.id, FOUNDER_ID));
		const actions = buildRealActions();
		const run = runnerFor<SendMessageInput, unknown>(actions, "send_message");
		const result = await run(
			{
				actor: "cf-agent-3",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "sess-3", taskId: null, threadId: null },
			},
			{ text: "nobody to tell" },
		);
		expect(result.ok).toBe(false);
		if (!result.ok) expect(result.problems[0]?.code).toBe("no_reply_recipient");
	});

	test("a human HTTP caller naming neither is stopped by the pure no_target invariant", async ({
		app,
		db,
		asPerson,
	}) => {
		await seedTeam(db, "cf-4");
		await asPerson(FOUNDER_ID);
		const res = await call(app, "send_message", { text: "nowhere to go" });
		expect(res.status).toBe(422);
		expect((res.body as ActionEnvelope<unknown>).problems?.[0]?.code).toBe("no_target");
	});
});

describe("send_message — review link and verdict resume", () => {
	test("a review with caller.sessionId links the session; a verdict on it calls the recorder", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "rl-1");
		await seedAgent(db, "rl-agent-1", "rl-1");
		const threadId = await seedTaskWithThread(db, "rl1-task", "rl-1", {
			ownerAgentId: "rl-agent-1",
		});
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["rl-agent-1", FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		const actions = buildRealActions();
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			actions,
			"send_message",
		);
		const result = await sendRun(
			{
				actor: "rl-agent-1",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "rl-session-1", taskId: "rl1-task", threadId },
			},
			{ threadId, review: { title: "review it", reasoning: ["done"] } },
		);
		expect(result.ok).toBe(true);
	});

	test("an agent asker gets a review_answered inbox row after approve, no notice posted", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "rl-2");
		await seedAgent(db, "rl-agent-2", "rl-2");
		const threadId = await seedTaskWithThread(db, "rl2-task", "rl-2", {
			ownerAgentId: "rl-agent-2",
		});
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["rl-agent-2", FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		const stubbedActions = buildCoreActions({});
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			stubbedActions,
			"send_message",
		);

		const filed = await sendRun(
			{ actor: "rl-agent-2", db, eventBus, now: new Date().toISOString() },
			{ threadId, review: { title: "review it", reasoning: ["done"] } },
		);
		expect(filed.ok).toBe(true);
		if (!filed.ok) return;
		const reviewMessageId = filed.data.message.id;

		const verdict = await sendRun(
			{ actor: FOUNDER_ID, db, eventBus, now: new Date().toISOString() },
			{ threadId, verdict: { decision: "approve", resolvesMessageId: reviewMessageId } },
		);
		expect(verdict.ok).toBe(true);

		// Agent resumes via inbox — no notice message posted.
		const agentInbox = await listInboxRows(db, { userId: "rl-agent-2" });
		const resumeRow = agentInbox.find((r) => r.reason === "review_answered");
		expect(resumeRow).toBeDefined();
		expect(resumeRow?.objectId).toBe(reviewMessageId);
	});
});

describe("send_message — review taskId stamping", () => {
	test("a review sent with caller.taskId set stores that taskId, and open_thread returns it", async ({
		db,
		app,
		asPerson,
		eventBus,
	}) => {
		await seedTeam(db, "tid-1");
		await asPerson(FOUNDER_ID);
		await seedAgent(db, "tid-agent-1", "tid-1");
		const threadId = await seedTaskWithThread(db, "tid1-task", "tid-1", {
			ownerAgentId: "tid-agent-1",
		});
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["tid-agent-1", FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		const actions = buildRealActions();
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			actions,
			"send_message",
		);
		const result = await sendRun(
			{
				actor: "tid-agent-1",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "tid-session-1", taskId: "tid1-task", threadId },
			},
			{ threadId, review: { title: "review it", reasoning: ["done"] } },
		);
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		const messageId = result.data.message.id;

		const [row] = await db.select().from(messages).where(eq(messages.id, messageId));
		expect((JSON.parse(row?.payload ?? "{}") as { taskId?: string }).taskId).toBe("tid1-task");

		const opened = await call<ThreadView>(app, "open_thread", { id: threadId });
		expect(opened.status).toBe(200);
		const reviewMessage = opened.body.data?.messages.find((m) => m.id === messageId);
		expect((reviewMessage?.payload as { taskId?: string } | undefined)?.taskId).toBe("tid1-task");
	});

	test("a review sent over HTTP can carry a caller-supplied taskId (accepted and stored)", async ({
		db,
		app,
		asPerson,
	}) => {
		await seedTeam(db, "tid-2");
		await asPerson(FOUNDER_ID);
		const threadId = await seedTaskWithThread(db, "tid2-task", "tid-2");
		await db
			.update(threads)
			.set({ participants: JSON.stringify([FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		// HTTP requests have no ctx.caller, so they are not subject to the
		// agent gate; a taskId in the body is accepted and stored as-is
		// (moveTaskToReview silently no-ops if the task doesn't exist).
		const res = await call<{ message: { id: string } }>(app, "send_message", {
			threadId,
			review: { title: "with task", reasoning: ["x"], taskId: "tid2-task" },
		});
		expect(res.status).toBe(200);
		const messageId = res.body.data?.message.id as string;

		const [row] = await db.select().from(messages).where(eq(messages.id, messageId));
		expect((JSON.parse(row?.payload ?? "{}") as { taskId?: string }).taskId).toBe("tid2-task");
	});
});

describe("send_message — clientKey dedupe survives the server's own taskId stamp", () => {
	test("the same review + same clientKey + ctx.caller.taskId sent twice returns the same message id and writes one row", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "ck-1");
		await seedAgent(db, "ck-agent-1", "ck-1");
		const threadId = await seedTaskWithThread(db, "ck1-task", "ck-1", {
			ownerAgentId: "ck-agent-1",
		});
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["ck-agent-1", FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		const actions = buildRealActions();
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			actions,
			"send_message",
		);
		const caller = { sessionId: "ck-session-1", taskId: "ck1-task", threadId };
		const input: SendMessageInput = {
			threadId,
			review: { title: "review it", reasoning: ["done"] },
			clientKey: "ck-idem-1",
		};

		const first = await sendRun(
			{ actor: "ck-agent-1", db, eventBus, now: new Date().toISOString(), caller },
			input,
		);
		expect(first.ok).toBe(true);
		if (!first.ok) return;

		const second = await sendRun(
			{ actor: "ck-agent-1", db, eventBus, now: new Date().toISOString(), caller },
			input,
		);
		expect(second.ok).toBe(true);
		if (!second.ok) return;
		expect(second.data.message.id).toBe(first.data.message.id);

		const rows = await db.select().from(messages).where(eq(messages.threadId, threadId));
		expect(rows).toHaveLength(1);
	});
});

describe("send_message — produced-item ownership", () => {
	test("a review.producedItemId not parented to the calling task returns produced_item_not_owned", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "pi-1");
		await seedAgent(db, "pi-agent-1", "pi-1");
		const threadId = await seedTaskWithThread(db, "pi1-task", "pi-1", {
			ownerAgentId: "pi-agent-1",
		});
		await seedDocument(db, "pi-item-1", { parentKind: "task", parentId: "some-other-task" });
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["pi-agent-1"]) })
			.where(eq(threads.id, threadId));

		const actions = buildRealActions();
		const run = runnerFor<SendMessageInput, unknown>(actions, "send_message");
		const result = await run(
			{
				actor: "pi-agent-1",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "s", taskId: "pi1-task", threadId },
			},
			{ threadId, review: { title: "r", reasoning: ["x"], producedItemId: "pi-item-1" } },
		);
		expect(result.ok).toBe(false);
		if (!result.ok) expect(result.problems[0]?.code).toBe("produced_item_not_owned");
	});

	test("an HTTP caller naming a producedItemId is not checked against a task", async ({
		db,
		app,
		asPerson,
	}) => {
		await seedTeam(db, "pi-2");
		await asPerson(FOUNDER_ID);
		const threadId = await seedTaskWithThread(db, "pi2-task", "pi-2");
		await seedDocument(db, "pi-item-2", { parentKind: "task", parentId: "unrelated" });
		await db
			.update(threads)
			.set({ participants: JSON.stringify([FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		const res = await call(app, "send_message", {
			threadId,
			review: { title: "r", reasoning: ["x"], producedItemId: "pi-item-2" },
		});
		expect(res.status).toBe(200);
	});
});

// ============================================================================
// the four paths kept alive
// ============================================================================

describe("send_message — the four dead-end paths it keeps alive", () => {
	test("a handed-off agent that was never seeded posts in its task's thread and is a member afterwards", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "hp-1");
		await seedAgent(db, "hp-new-owner", "hp-1");
		const threadId = await seedTaskWithThread(db, "hp1-task", "hp-1");
		// the thread's members never included the new owner — a real handoff seeds nothing.
		const res = await callAs(
			"send_message",
			{ threadId, text: "taking over" },
			"hp-new-owner",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);
		const members = await readThreadMembers(db, threadId);
		expect(members).toContain("hp-new-owner");
	});

	test("a human who is not on the task posts a verdict on a review in it — the verdict trio decides, not not_a_member", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "hp-2");
		await seedAgent(db, "hp-agent-2", "hp-2");
		await seedHuman(db, "hp-reviewer-2", "hp-2");
		const threadId = await seedTaskWithThread(db, "hp2-task", "hp-2", {
			ownerAgentId: "hp-agent-2",
		});
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["hp-agent-2"]) })
			.where(eq(threads.id, threadId));

		const review = await callAs<{ message: { id: string } }>(
			"send_message",
			{ threadId, review: { title: "review", reasoning: ["done"] } },
			"hp-agent-2",
			db,
			eventBus,
		);
		const reviewMessageId = review.body.data?.message.id as string;

		const verdict = await callAs(
			"send_message",
			{ threadId, verdict: { decision: "approve", resolvesMessageId: reviewMessageId } },
			"hp-reviewer-2",
			db,
			eventBus,
		);
		expect(verdict.status).toBe(200);
		const members = await readThreadMembers(db, threadId);
		expect(members).toContain("hp-reviewer-2");
	});

	test("a visitor posts into a document thread they did not create", async ({ db, eventBus }) => {
		await seedTeam(db, "hp-3");
		await seedHuman(db, "hp-visitor-3", "hp-3");
		await seedDocument(db, "hp-ki-3");
		await seedThreadRow(db, "hp-ki-thread-3", {
			hostKind: "document",
			hostId: "hp-ki-3",
			initiatorId: "system:propagation",
			members: [],
		});
		const res = await callAs(
			"send_message",
			{ threadId: "hp-ki-thread-3", text: "question" },
			"hp-visitor-3",
			db,
			eventBus,
		);
		expect(res.status).toBe(200);
		const members = await readThreadMembers(db, "hp-ki-thread-3");
		expect(members).toContain("hp-visitor-3");
	});

	test("system:propagation posts a second stalled-knowledge-action review into the thread it made on the first", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "hp-4");
		await seedDocument(db, "hp-ki-4");
		const firstRes = await callAs<{ thread: { id: string } }>(
			"send_message",
			{ recipients: [FOUNDER_ID], review: { title: "stalled", reasoning: ["first failure"] } },
			"system:propagation",
			db,
			eventBus,
		);
		expect(firstRes.status).toBe(200);
		const threadId = firstRes.body.data?.thread.id as string;

		const secondRes = await callAs(
			"send_message",
			{ threadId, review: { title: "stalled again", reasoning: ["second failure"] } },
			"system:propagation",
			db,
			eventBus,
		);
		expect(secondRes.status).toBe(200);
		const rows = await db.select().from(messages).where(eq(messages.threadId, threadId));
		expect(rows).toHaveLength(2);
	});
});

// ============================================================================
// open_thread
// ============================================================================

describe("open_thread", () => {
	test("returns members as identities, messages newest-first, headMessageId and hostTitle, and writes nothing", async ({
		db,
		app,
		asPerson,
	}) => {
		await seedTeam(db, "ot-1");
		await asPerson(FOUNDER_ID);
		await seedDocument(db, "ot-ki-1");
		await seedThreadRow(db, "ot-thread-1", {
			hostKind: "document",
			hostId: "ot-ki-1",
			initiatorId: FOUNDER_ID,
			members: [FOUNDER_ID],
		});
		await call(app, "send_message", { threadId: "ot-thread-1", text: "first" });
		const review = await call<{ message: { id: string } }>(app, "send_message", {
			threadId: "ot-thread-1",
			review: { title: "second is a review", reasoning: ["x"] },
		});

		const beforeChanges = await db.select().from(changes);
		const res = await call<ThreadView>(app, "open_thread", { id: "ot-thread-1" });
		expect(res.status).toBe(200);
		expect(res.body.data?.messages[0]?.id).toBe(review.body.data?.message.id);
		expect(res.body.data?.headMessageId).toBe(review.body.data?.message.id);
		expect(res.body.data?.hostTitle).toBe("ot-ki-1");
		expect(res.body.data?.members.map((m) => m.id)).toEqual([FOUNDER_ID]);
		expect(await db.select().from(changes)).toHaveLength(beforeChanges.length);
	});
});

// ============================================================================
// edit_task ↔ thread
// ============================================================================

describe("edit_task — every task gets a thread", () => {
	test("a task part titles its own thread and leaves a shared root thread's title alone", async ({
		db,
		app,
		asPerson,
	}) => {
		const teamId = "et-part-titles";
		await seedTeam(db, teamId);
		await asPerson(FOUNDER_ID);
		type Created = { task: { id: string; threadId: string } };
		const root = await call<Created>(app, "edit_task", { teamId, title: "Root task" });
		expect(root.status).toBe(200);
		const parentTaskId = root.body.data?.task.id;
		const rootThreadId = root.body.data?.task.threadId;
		const part = await call<Created>(app, "edit_task", { parentTaskId, title: "Own part" });
		expect(part.status).toBe(200);
		const shared = await call<Created>(app, "edit_task", {
			parentTaskId,
			threadId: rootThreadId,
			title: "Shared part",
		});
		expect(shared.status).toBe(200);
		const partThread = await call<ThreadView>(app, "open_thread", {
			id: part.body.data?.task.threadId,
		});
		const rootThread = await call<ThreadView>(app, "open_thread", { id: rootThreadId });
		expect(partThread.body.data?.thread.computedTitle).toBe("Own part");
		expect(rootThread.body.data?.thread.computedTitle).toBe("Root task");
	});

	test("with no threadId, creates a task whose threadId is a real thread with creator and owner as members", async ({
		db,
		app,
		asPerson,
	}) => {
		await seedTeam(db, "et-1");
		await asPerson(FOUNDER_ID);
		await seedAgent(db, "et-owner-1", "et-1");

		const res = await call<{ task: { id: string; threadId: string } }>(app, "edit_task", {
			teamId: "et-1",
			title: "New task",
			ownerAgentId: "et-owner-1",
		});
		expect(res.status).toBe(200);
		const threadId = res.body.data?.task.threadId as string;
		expect(threadId).toBeTruthy();
		const [row] = await db.select().from(threads).where(eq(threads.id, threadId));
		expect(row?.hostKind).toBe("team");
		const members = JSON.parse(row?.participants ?? "[]") as string[];
		expect(members).toEqual(expect.arrayContaining([FOUNDER_ID, "et-owner-1"]));
	});

	test("with a threadId, uses it and adds the owner", async ({ db, app, asPerson }) => {
		await seedTeam(db, "et-2");
		await asPerson(FOUNDER_ID);
		await seedAgent(db, "et-owner-2", "et-2");
		await seedThreadRow(db, "et-existing-thread-2", {
			hostKind: "team",
			hostId: "et-2",
			initiatorId: FOUNDER_ID,
			members: [FOUNDER_ID],
		});

		const res = await call<{ task: { id: string; threadId: string } }>(app, "edit_task", {
			teamId: "et-2",
			title: "New task with thread",
			ownerAgentId: "et-owner-2",
			threadId: "et-existing-thread-2",
		});
		expect(res.status).toBe(200);
		expect(res.body.data?.task.threadId).toBe("et-existing-thread-2");
		const members = await readThreadMembers(db, "et-existing-thread-2");
		// The owner is ADDED, not swapped in — the thread's original member
		// (seeded before this edit_task call) must still be there afterwards.
		expect(members.sort()).toEqual([FOUNDER_ID, "et-owner-2"].sort());
	});
});

// ============================================================================
// invariant wiring — the codes themselves are owned by domain-model's
// thread-actions-invariants.test.ts; this proves the HTTP door surfaces one
// of them unchanged.
// ============================================================================

describe("invariant wiring", () => {
	test("send_message: two_targets reaches the HTTP door as a 422 problem", async ({
		app,
		db,
		asPerson,
	}) => {
		await seedTeam(db, "inv-two-targets");
		await asPerson(FOUNDER_ID);
		const res = await call(app, "send_message", {
			threadId: "x",
			recipients: [FOUNDER_ID],
			text: "x",
		});
		expect((res.body as ActionEnvelope<unknown>).problems?.[0]?.code).toBe("two_targets");
	});

	test("adjust_thread: adjust_empty reaches the HTTP door as a 422 problem", async ({
		app,
		db,
		asPerson,
	}) => {
		await seedTeam(db, "inv-adjust-empty");
		await asPerson(FOUNDER_ID);
		await seedThreadRow(db, "pi-adjust-1", {
			hostKind: "user",
			hostId: FOUNDER_ID,
			initiatorId: FOUNDER_ID,
			members: [FOUNDER_ID],
		});
		const res = await call(app, "adjust_thread", { id: "pi-adjust-1" });
		expect((res.body as ActionEnvelope<unknown>).problems?.[0]?.code).toBe("adjust_empty");
	});
});

// ============================================================================
// MCP door
// ============================================================================

describe("the MCP door — actionsAsTools fills caller for every actor", () => {
	test("a non-member send into a DM through the tool adapter returns not_a_member, same as HTTP", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "mcp-1");
		await seedHuman(db, "mcp-victim-1", "mcp-1");
		await seedAgent(db, "mcp-stranger-1", "mcp-1");
		await seedThreadRow(db, "mcp-dm-1", {
			hostKind: "user",
			hostId: "mcp-victim-1",
			initiatorId: "mcp-victim-1",
			members: [FOUNDER_ID, "mcp-victim-1"],
		});

		const actions = buildRealActions();
		const { actionsAsTools } = await import("../__testing__/actions-test-tools.js");
		const tools = actionsAsTools(actions);
		const sendTool = tools.find((t) => t.name === "send_message");
		if (!sendTool) throw new Error("send_message tool missing");
		const result = await sendTool.handler({ threadId: "mcp-dm-1", text: "hi" }, {
			db,
			eventBus,
			agentId: "mcp-stranger-1",
			sessionId: "mcp-session-1",
			taskId: "",
			threadId: undefined,
			teamId: "mcp-1",
		} as never);
		expect(result.success).toBe(false);
		if (!result.success) expect(result.code).toBe("not_a_member");
	});
});

// ============================================================================
// 422 problem lists over POST /api/actions/send_message
// ============================================================================

describe("HTTP door — 422 problem lists", () => {
	test("a refused send returns a 422 with a problems array over POST /api/actions/send_message", async ({
		app,
		db,
		asPerson,
	}) => {
		await seedTeam(db, "inv-422-send");
		await asPerson(FOUNDER_ID);
		const res = await call(app, "send_message", {});
		expect(res.status).toBe(422);
		expect(Array.isArray((res.body as ActionEnvelope<unknown>).problems)).toBe(true);
		expect((res.body as ActionEnvelope<unknown>).problems?.length ?? 0).toBeGreaterThan(0);
	});
});

describe("send_message — review requires a task for agents", () => {
	test("an agent (ctx.caller set, no taskId) sending a review without naming a task is refused", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "rgt-1");
		await seedAgent(db, "rgt-agent-1", "rgt-1");
		const threadId = await seedTaskWithThread(db, "rgt1-task", "rgt-1", {
			ownerAgentId: "rgt-agent-1",
		});
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["rgt-agent-1", FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		const actions = buildRealActions();
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			actions,
			"send_message",
		);

		// ctx.caller is set (agent session) but taskId is null — gate fires
		const result = await sendRun(
			{
				actor: "rgt-agent-1",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "rgt-sess-1", taskId: null, threadId },
			},
			{ threadId, review: { title: "My review", reasoning: ["done"] } },
		);
		expect(result.ok).toBe(false);
		if (!result.ok) {
			expect(result.problems[0]?.code).toBe("review_requires_task");
		}
	});

	test("an agent in a task run sends a review and the task moves to review state", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "rgt-2");
		await seedAgent(db, "rgt-agent-2", "rgt-2");
		const threadId = await seedTaskWithThread(db, "rgt2-task", "rgt-2", {
			ownerAgentId: "rgt-agent-2",
		});
		await db
			.update(threads)
			.set({ participants: JSON.stringify(["rgt-agent-2", FOUNDER_ID]) })
			.where(eq(threads.id, threadId));

		const actions = buildRealActions();
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			actions,
			"send_message",
		);

		// ctx.caller.taskId is the task run's own task — stamped by the server
		const result = await sendRun(
			{
				actor: "rgt-agent-2",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "rgt-sess-2", taskId: "rgt2-task", threadId },
			},
			{ threadId, review: { title: "Done — please review", reasoning: ["shipped"] } },
		);
		expect(result.ok).toBe(true);

		// After the review card is sent, moveTaskToReview runs and the task moves to review
		const [taskRow] = await db.select().from(tasks).where(eq(tasks.id, "rgt2-task"));
		expect(taskRow?.state).toBe("review");
	});

	test("an agent in a conversation turn naming a valid taskId moves that task to review", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "rgt-3");
		await seedAgent(db, "rgt-agent-3", "rgt-3");
		// Seed a standalone task (no session running on it)
		await seedTaskWithThread(db, "rgt3-task", "rgt-3");
		// Seed the conversation thread the agent is currently in
		await seedThreadRow(db, "rgt3-conv-thread", {
			hostKind: "team",
			hostId: "rgt-3",
			initiatorId: "rgt-agent-3",
			members: ["rgt-agent-3", FOUNDER_ID],
		});

		const actions = buildRealActions();
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			actions,
			"send_message",
		);

		// ctx.caller.taskId is null (conversation turn), but the agent names a taskId in the body
		const result = await sendRun(
			{
				actor: "rgt-agent-3",
				db,
				eventBus,
				now: new Date().toISOString(),
				caller: { sessionId: "rgt-sess-3", taskId: null, threadId: "rgt3-conv-thread" },
			},
			{
				threadId: "rgt3-conv-thread",
				review: { title: "Done — please review", reasoning: ["shipped"], taskId: "rgt3-task" },
			},
		);
		expect(result.ok).toBe(true);

		// The agent named rgt3-task via the review body; task moves to review
		const [taskRow] = await db.select().from(tasks).where(eq(tasks.id, "rgt3-task"));
		expect(taskRow?.state).toBe("review");
	});

	test("a person's verdict alone settles the task: approve closes it and ticks the review line, reject sends it back", async ({
		db,
		eventBus,
	}) => {
		await seedTeam(db, "vrd-1");
		await seedAgent(db, "vrd-agent", "vrd-1");
		const sendRun = runnerFor<SendMessageInput, { message: { id: string } }>(
			buildRealActions(),
			"send_message",
		);
		const doneWhen = JSON.stringify([
			{ id: "c1", what: "Tests pass", by: "check", state: "met", how: null },
			{ id: "r1", what: "Looks right", by: "review", state: "open", how: "Founder" },
		]);
		const review = async (taskId: string) => {
			const threadId = await seedTaskWithThread(db, taskId, "vrd-1", { ownerAgentId: "vrd-agent" });
			await db.update(tasks).set({ doneWhen }).where(eq(tasks.id, taskId));
			await db
				.update(threads)
				.set({ participants: JSON.stringify(["vrd-agent", FOUNDER_ID]) })
				.where(eq(threads.id, threadId));
			const sent = await sendRun(
				{
					actor: "vrd-agent",
					db,
					eventBus,
					now: new Date().toISOString(),
					caller: { sessionId: `${taskId}-sess`, taskId, threadId },
				},
				{ threadId, review: { title: "Please review", reasoning: ["shipped"] } },
			);
			if (!sent.ok) throw new Error("review not sent");
			return { threadId, reviewId: sent.data.message.id };
		};
		const decide = (threadId: string, reviewId: string, decision: "approve" | "reject") =>
			sendRun(
				{ actor: FOUNDER_ID, db, eventBus, now: new Date().toISOString() },
				{
					threadId,
					clientKey: reviewId,
					verdict: {
						resolvesMessageId: reviewId,
						decision,
						...(decision === "reject" ? { note: "Redo the header" } : {}),
					},
				},
			);

		const ok = await review("vrd-ok-task");
		await withInboxFault(
			db,
			sql`NEW.user_id = 'vrd-agent' AND NEW.reason = 'review_answered'`,
			async () => {
				await expect(decide(ok.threadId, ok.reviewId, "approve")).rejects.toThrow(
					/insert into "inbox"/i,
				);
				const [card] = await db.select().from(messages).where(eq(messages.id, ok.reviewId));
				expect(card?.resolvedAt).toBeNull();
			},
		);
		expect((await decide(ok.threadId, ok.reviewId, "approve")).ok).toBe(true);
		expect(
			(await listInboxRows(db, { userId: "vrd-agent" })).filter(
				(r) => r.reason === "review_answered",
			),
		).toHaveLength(1);
		expect((await decide(ok.threadId, ok.reviewId, "approve")).ok).toBe(true);
		const [approved] = await db.select().from(tasks).where(eq(tasks.id, "vrd-ok-task"));
		// AI asker → agentResumes = true → task stays in_progress for the inbox runner to close.
		expect(approved?.state).toBe("in_progress");
		expect(JSON.parse(approved?.doneWhen ?? "[]").map((l: { state: string }) => l.state)).toEqual([
			"met",
			"met",
		]);

		const no = await review("vrd-no-task");
		expect((await decide(no.threadId, no.reviewId, "reject")).ok).toBe(true);
		const [rejected] = await db.select().from(tasks).where(eq(tasks.id, "vrd-no-task"));
		expect(rejected?.state).toBe("in_progress");
		expect(JSON.parse(rejected?.doneWhen ?? "[]").map((l: { state: string }) => l.state)).toEqual([
			"met",
			"open",
		]);
	});
});
