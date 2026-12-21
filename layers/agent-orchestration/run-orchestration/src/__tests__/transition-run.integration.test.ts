import { sessions } from "@hyperidle/runner-db";
import { buildNeverCalledPorts, expect, test } from "../__testing__/test-fixtures.js";
import { transitionRun } from "../transition-run.js";

test.for([
	["completed", "done"],
	["not_returned", "done"],
	["stopped", "stopped"],
	["crashed", "crashed"],
] as const)(
	"terminal outcome %s writes %s and emits once",
	async ([outcome, state], { runnerDb, eventBus }) => {
		const db = runnerDb;
		const sessionId = "session";
		await db.insert(sessions).values({
			id: sessionId,
			agentId: "agent",
			modelTier: "workhorse",
			startedAt: new Date().toISOString(),
			state: "active",
		});
		const emitted: unknown[] = [];
		eventBus.on("session_ended", (event) => emitted.push(event));
		const deps = { db, eventBus, ports: buildNeverCalledPorts() };
		const context = {
			sessionId,
			agentId: "agent",
			taskId: null,
			traceId: "trace",
			sandboxPath: "/test",
			ingestion: { dispose() {} },
		};
		const brokenContext = {
			...context,
			ingestion: {
				dispose() {
					throw new Error("dispose failed");
				},
			},
		};
		const tokensByTier =
			outcome === "completed" || outcome === "crashed"
				? { workhorse: { prompt: 12, completion: 4 } }
				: {};
		const crash = {
			target: "session",
			disposition: "crash",
			context: {
				...brokenContext,
				harnessType: "codex",
				requestContext: {
					requestId: "request",
					sourceKind: "task",
					sourceId: "task",
					sourceCorrelation: { taskId: "task", teamId: "team" },
				},
			},
			errorMessage: "harness failed",
			tokensByTier,
		} as const;
		if (outcome === "crashed") {
			await expect(
				transitionRun(deps, { target: "session", disposition: "end", context: brokenContext }),
			).rejects.toThrow("dispose failed");
			expect(emitted).toEqual([]);
			expect(await transitionRun(deps, crash)).toBe(true);
		} else {
			expect(
				await transitionRun(deps, {
					target: "session",
					disposition: "end",
					context,
					...(outcome === "completed" ? {} : { terminalOutcome: outcome }),
					tokensByTier,
				}),
			).toBeUndefined();
		}
		expect(await transitionRun(deps, crash)).toBe(false);
		expect(await db.select().from(sessions)).toMatchObject([
			{ state, outcome, endedAt: expect.any(String) },
		]);
		expect(emitted).toStrictEqual([
			{
				type: "session_ended",
				streamId: sessionId,
				sessionId,
				agentId: "agent",
				taskId: null,
				outcome,
				timestamp: expect.any(Number),
				...(Object.keys(tokensByTier).length > 0 ? { tokensByTier } : {}),
				...(outcome === "crashed"
					? {
							...crash.context.requestContext,
							harnessType: "codex",
							errorMessage: crash.errorMessage,
						}
					: {}),
			},
		]);
	},
);
