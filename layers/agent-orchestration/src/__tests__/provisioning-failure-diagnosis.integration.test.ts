/**
 * A pre-admission provisioning failure must leave a diagnosable record.
 *
 * These tests go through the REAL composition root
 * (`buildRunOrchestrationComposition`), never `run-orchestration`'s own
 * `__tests__/test-fixtures.ts` — a port tested only through a hand-built
 * stand-in proves nothing about the wiring the server actually runs, the
 * same reason this Layer's `boot-provisioning-wiring.integration.test.ts`
 * exists.
 */

import { type HyperIdleDb, teams, users, userTeams } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { agentSessionRequests, type RunnerDb, sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { describe, vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import {
	buildRunOrchestrationComposition,
	type ProvisionSessionDeps,
} from "../services/run-orchestration-composition.js";

const TEAM_ID = "team-provdiag";
const AGENT_ID = "agent-provdiag";
const REQUEST_ID = "request-provdiag";
const SUBSCRIPTION_FIRE_ID = "subscription-fire-provdiag";
const NOW = "2026-08-28T14:49:37.000Z";

/**
 * The reason the pool itself gives when nothing is registered — the real
 * production case, where harness discovery found no binary on this host.
 * Asserting on the message is the point: the code alone never identified this
 * failure, and the message it used to carry ("all adapters are at capacity")
 * described a different problem entirely.
 */
const POOL_EMPTY = "no harness adapters are registered";

async function seed(db: HyperIdleDb, runnerDb: RunnerDb): Promise<void> {
	await db.insert(teams).values({ id: TEAM_ID, name: "Prov Diag", createdAt: NOW });
	await db.insert(users).values({
		id: AGENT_ID,
		kind: "ai",
		name: "Provisioning Diag Agent",
		role: "builder",
		status: "active",
		createdAt: NOW,
	});
	await db.insert(userTeams).values({ userId: AGENT_ID, teamId: TEAM_ID });
	await runnerDb.insert(agentSessionRequests).values({
		id: REQUEST_ID,
		sourceKind: "subscription",
		sourceId: SUBSCRIPTION_FIRE_ID,
		streamId: `subscription:${SUBSCRIPTION_FIRE_ID}`,
		agentId: AGENT_ID,
		teamId: TEAM_ID,
		promptMode: "subscription",
		idempotencyKey: `subscription:${SUBSCRIPTION_FIRE_ID}`,
		sourceCorrelationJson: JSON.stringify({
			subscriptionId: "subscription-provdiag",
			teamId: TEAM_ID,
		}),
		payloadJson: JSON.stringify({
			agentConfig: { kind: "ai", status: "active", role: "builder", teamId: TEAM_ID },
		}),
		status: "pending",
		createdAt: NOW,
		updatedAt: NOW,
	});
}

/**
 * The real composition, with only the execution adapters stubbed — those are
 * opaque values a composition root hands in, and none of them is the subject
 * here. The adapter pool selects NOTHING, which drives `admitSession` into
 * its Phase 3 pre-admission throw.
 */
function buildDeps(runnerDb: RunnerDb, eventBus: EventBus): ProvisionSessionDeps {
	return {
		db: runnerDb,
		eventBus,
		adapterPool: {
			select: () => null,
			release: () => {},
			describeSelectFailure: () =>
				"no harness adapters are registered — no local harness was discovered on this host, or this server runs no agents",
			isAtCapacity: () => false,
		},
	} as unknown as ProvisionSessionDeps;
}

function buildComposition() {
	return buildRunOrchestrationComposition({
		harnessRuntime: {
			enforcementRegistry: {},
			createReturnGate: vi.fn(),
			evaluateReturn: vi.fn(),
			provisionReturnHook: vi.fn(),
			writeCliMcpConfig: vi.fn(),
			writePluginStdioMcpEntries: vi.fn(),
			openMcpBridge: vi.fn(async () => ({ token: "t", url: "u" })),
			closeMcpBridge: vi.fn(async () => {}),
		} as never,
		returnStatusTool: { forRegistry: vi.fn() } as never,
	});
}

async function runUntilProvisioningFails(runnerDb: RunnerDb, eventBus: EventBus): Promise<void> {
	const [request] = await runnerDb
		.select()
		.from(agentSessionRequests)
		.where(eq(agentSessionRequests.id, REQUEST_ID));
	if (!request) throw new Error("seed failed");
	await expect(
		buildComposition().runSession(buildDeps(runnerDb, eventBus), {
			mode: "durable",
			request,
		}),
	).rejects.toThrow(POOL_EMPTY);
}

describe("pre-admission provisioning failure diagnosis", () => {
	test("records the failure MESSAGE on the request, not just a bare code", async ({
		db,
		runnerDb,
	}) => {
		await seed(db, runnerDb);
		await runUntilProvisioningFails(runnerDb, new EventBus());

		const [row] = await runnerDb
			.select()
			.from(agentSessionRequests)
			.where(eq(agentSessionRequests.id, REQUEST_ID));

		expect(row?.status).toBe("failed");
		// `err.name` used to be the code, so a plain `new Error` landed as the
		// literal string "Error" — a code that identifies nothing.
		expect(row?.errorCode).toBe("NoAvailableHarnessError");
		// The defect: production stored null here, so no failure was ever
		// diagnosable from the database.
		expect(row?.errorMessage).toContain(POOL_EMPTY);
	});

	test("does not orphan the reserved session in state active", async ({ db, runnerDb }) => {
		await seed(db, runnerDb);
		await runUntilProvisioningFails(runnerDb, new EventBus());

		// `reserveOrAdoptSession` inserts the row BEFORE `admitSession` runs, so
		// a pre-admission throw leaves it behind. The product then shows an
		// agent working forever on work that already failed.
		const [session] = await runnerDb
			.select()
			.from(sessions)
			.where(eq(sessions.requestId, REQUEST_ID));

		expect(session).toBeDefined();
		expect(session?.state).not.toBe("active");
		expect(session?.endedAt).not.toBeNull();
	});

	test("carries the failure detail on the lifecycle event so core can record it", async ({
		db,
		runnerDb,
	}) => {
		await seed(db, runnerDb);
		const eventBus = new EventBus();
		const lifecycle: Array<Record<string, unknown>> = [];
		eventBus.on("agent_run_lifecycle_changed", (event) => {
			lifecycle.push(event as unknown as Record<string, unknown>);
		});

		await runUntilProvisioningFails(runnerDb, eventBus);

		// Without this, core-api has nothing to record the failure against —
		// which is why the row's `error_message` is null in production too.
		expect(lifecycle).toHaveLength(1);
		expect(lifecycle[0]).toMatchObject({ state: "failed" });
		expect(lifecycle[0]?.errorMessage).toContain(POOL_EMPTY);
	});

	test("carries errorMessage on the admission-failed event so the UI can show the real cause", async ({
		db,
		runnerDb,
	}) => {
		await seed(db, runnerDb);
		const eventBus = new EventBus();
		const admitted: Array<Record<string, unknown>> = [];
		eventBus.on("agent_run_admission_failed", (event) => {
			admitted.push(event as unknown as Record<string, unknown>);
		});

		await runUntilProvisioningFails(runnerDb, eventBus);

		// The runner posts the real cause to the thread; without errorMessage on
		// this event it can only show the wrong hard-coded message.
		expect(admitted).toHaveLength(1);
		expect(admitted[0]?.failureCode).toBe("PROVISIONING_FAILED");
		expect(admitted[0]?.errorMessage).toContain(POOL_EMPTY);
	});
});
