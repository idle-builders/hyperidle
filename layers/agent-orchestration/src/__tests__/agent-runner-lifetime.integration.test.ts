import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import * as runs from "@hyperidle/run-orchestration";
import { vi } from "vitest";
import { expect, test } from "../__testing__/test-fixtures.js";
import { type AgentRunnerDeps, createAgentRunner } from "../runner/agent-runner.js";
import { DoorError } from "../runner/core-door.js";

function deferred() {
	let resolve = () => {};
	const promise = new Promise<void>((finish) => {
		resolve = finish;
	});
	return { promise, resolve };
}

for (const stage of [
	"held keys",
	"moved-away keys",
	"sweep",
	"automatic take",
	"manual take",
	"cleanup",
] as const) {
	test(`shutdown waits for ${stage} without adding subscriptions`, async ({
		runnerDb,
		eventBus,
	}) => {
		const entered = deferred();
		const release = deferred();
		async function hold() {
			entered.resolve();
			await release.promise;
		}
		const subscription = vi.fn(() => dispose);
		const dispose = vi.fn();
		const timer = vi.spyOn(globalThis, "setInterval");
		const listen = vi.spyOn(eventBus, "on");
		const loadHeld = runs.loadHeldAgentRunnerKeys;
		const space = await mkdtemp(join(tmpdir(), "runner-lifetime-"));
		const door: AgentRunnerDeps["door"] = {
			async call<O>(key: string, action: string) {
				if (action === "open_task") {
					await hold();
					return { ok: false, problems: [] };
				}
				if (action === "edit_user") {
					await hold();
					return { ok: true, data: { key: "agent-key" } as O };
				}
				if (action === "search_users") {
					return {
						ok: true,
						data: [{ id: "agent", kind: "ai", status: "active", ownerUserId: "person" }] as O,
					};
				}
				if (stage === "sweep") await hold();
				return {
					ok: true,
					data: (key === "person-key" ? { user: { id: "person", teams: [] } } : {}) as O,
				};
			},
		};
		const runner = createAgentRunner({
			db: runnerDb,
			eventBus,
			door,
			personKey: () => (stage === "cleanup" ? undefined : "person-key"),
			subscribeInbox: subscription,
		});
		try {
			if (stage === "held keys" || stage === "cleanup") {
				await runs.persistAgentRunnerKey(runnerDb, "agent", "agent-key");
			}
			if (stage === "held keys") {
				vi.spyOn(runs, "loadHeldAgentRunnerKeys").mockImplementationOnce(async (db) => {
					await hold();
					return loadHeld(db);
				});
			}
			if (stage === "moved-away keys") {
				await runs.persistAgentRunnerKey(runnerDb, "agent", "agent-key");
				await runs.markAgentRunnerKeyMovedAway(runnerDb, "agent");
				const loadMovedAway = runs.loadMovedAwayAgentIds;
				vi.spyOn(runs, "loadMovedAwayAgentIds").mockImplementationOnce(async (db) => {
					await hold();
					return loadMovedAway(db);
				});
			}
			if (stage === "cleanup") {
				await mkdir(join(space, "tasks", "task"), { recursive: true });
				await runs.writeAgentRunConfig(runnerDb, "agent", { spacePath: space });
			}
			const work = stage === "manual take" ? runner.takeAgent("agent") : runner.start();
			await entered.promise;
			if (stage === "cleanup") await work;
			const listenerCount = listen.mock.calls.length;
			const sweepTimers = () => timer.mock.calls.filter(([, delay]) => delay === 30_000).length;
			const timersBeforeStop = sweepTimers();
			const finished = vi.fn();
			const stops = [runner.stop().then(finished), runner.stop().then(finished)];
			await new Promise((resolve) => setImmediate(resolve));
			const finishedEarly = finished.mock.calls.length;
			release.resolve();
			await Promise.all([work, ...stops]);
			expect(finishedEarly).toBe(0);
			expect(listen).toHaveBeenCalledTimes(listenerCount);
			expect(sweepTimers()).toBe(timersBeforeStop);
			expect(subscription).toHaveBeenCalledTimes(Number(stage === "cleanup"));
			expect(dispose).toHaveBeenCalledTimes(Number(stage === "cleanup"));
			const persisted = stage !== "moved-away keys" && stage !== "sweep";
			expect((await loadHeld(runnerDb)).map((row) => row.agentKey)).toEqual(
				persisted ? ["agent-key"] : [],
			);
			expect(runner.movedAwayAgentIds()).toEqual([]);
		} finally {
			release.resolve();
			await runner.stop();
			vi.restoreAllMocks();
			await rm(space, { recursive: true, force: true });
		}
	});
}

for (const stage of ["before start", "during subscribe", "failed start"] as const) {
	test(`shutdown is safe ${stage}`, async ({ runnerDb, eventBus }) => {
		await runs.persistAgentRunnerKey(runnerDb, "agent", "agent-key");
		const dispose = vi.fn();
		const open = vi.fn(async () => ({ ok: false as const, problems: [] }));
		const runner = createAgentRunner({
			db: runnerDb,
			eventBus,
			door: { call: open },
			personKey: () => undefined,
			subscribeInbox: () => {
				void runner.stop();
				if (stage === "failed start") throw new Error("subscribe failed");
				return dispose;
			},
		});
		if (stage === "before start") await runner.stop();
		const startup = runner.start().catch((error: unknown) => error);
		expect(await startup).toEqual(
			stage === "failed start" ? new Error("subscribe failed") : undefined,
		);
		await runner.stop();
		expect(open).not.toHaveBeenCalled();
		expect(dispose).toHaveBeenCalledTimes(Number(stage === "during subscribe"));
	});
}

test("starts polling once and ignores stale nudges after shutdown", async ({
	runnerDb,
	eventBus,
}) => {
	await runs.persistAgentRunnerKey(runnerDb, "agent", "agent-key");
	const inbox = vi.fn(async () => ({ ok: false as const, problems: [] }));
	const unsubscribe = vi.fn();
	const subscribe = vi.fn((_id: string, _nudge: () => void) => unsubscribe);
	const runner = createAgentRunner({
		db: runnerDb,
		eventBus,
		door: { call: inbox },
		personKey: () => undefined,
		subscribeInbox: subscribe,
	});
	await Promise.all([runner.start(), runner.start()]);
	unsubscribe.mockImplementationOnce(() => runner.stop());
	const stopping = runner.stop();
	expect(unsubscribe).toHaveBeenCalledTimes(1);
	await stopping;
	inbox.mockClear();
	subscribe.mock.calls[0]?.[1]();
	expect(subscribe).toHaveBeenCalledTimes(1);
	expect(inbox).not.toHaveBeenCalled();
});

test("a late 401 during shutdown cannot mark a replacement key moved away", async ({
	runnerDb,
	eventBus,
}) => {
	await runs.persistAgentRunnerKey(runnerDb, "agent", "old");
	const reading = deferred();
	const rotated = deferred();
	const release = deferred();
	const subscribe = vi.fn(() => () => {});
	const runner = createAgentRunner({
		db: runnerDb,
		eventBus,
		personKey: () => "person",
		subscribeInbox: subscribe,
		door: {
			async call<O>(key: string, action: string) {
				if (key === "old") {
					reading.resolve();
					await release.promise;
					throw new DoorError("rotated", 401);
				}
				if (action === "edit_user") {
					rotated.resolve();
					return { ok: true, data: { key: "new" } as O };
				}
				return { ok: false, problems: [] };
			},
		},
	});
	const startup = runner.start();
	await reading.promise;
	const take = runner.takeAgent("agent");
	await rotated.promise;
	const stop = runner.stop();
	await take;
	release.resolve();
	await Promise.all([startup, stop]);
	expect(subscribe).toHaveBeenCalledTimes(1);
	expect(await runs.loadHeldAgentRunnerKeys(runnerDb)).toEqual([
		{ agentId: "agent", agentKey: "new", movedAway: false },
	]);
});

test("overlapping automatic and manual takes release both subscriptions", async ({
	runnerDb,
	eventBus,
}) => {
	const automatic = deferred();
	const release = deferred();
	const dispose = vi.fn();
	const runner = createAgentRunner({
		db: runnerDb,
		eventBus,
		personKey: () => "person",
		subscribeInbox: () => dispose,
		door: {
			async call<O>(key: string, action: string) {
				if (key !== "person") return { ok: false, problems: [] };
				if (action === "search_users") {
					return {
						ok: true,
						data: [{ id: "agent", kind: "ai", status: "active", ownerUserId: "person" }] as O,
					};
				}
				if (action === "edit_user") {
					if (first) {
						first = false;
						automatic.resolve();
						await release.promise;
						return { ok: true, data: { key: "automatic" } as O };
					}
					return { ok: true, data: { key: "manual" } as O };
				}
				return { ok: true, data: { user: { id: "person", teams: [] } } as O };
			},
		},
	});
	let first = true;
	const startup = runner.start();
	await automatic.promise;
	await runner.takeAgent("agent");
	release.resolve();
	await startup;
	await runner.stop();
	expect(dispose).toHaveBeenCalledTimes(2);
});

for (const mode of ["reentrant stop during rotation", "throwing listener"] as const) {
	test(`releases each subscription once despite ${mode}`, async ({ runnerDb, eventBus }) => {
		const off = vi.fn();
		const second = vi.fn();
		const runner = createAgentRunner({
			db: runnerDb,
			eventBus,
			personKey: () => "person",
			subscribeInbox: (id) => (id === "one" ? off : second),
			door: {
				async call<O>(_key: string, action: string) {
					if (action === "edit_user") return { ok: true, data: { key: "new" } as O };
					return { ok: false, problems: [] };
				},
			},
		});
		await runner.takeAgent("one");
		await runner.takeAgent("two");
		if (mode === "throwing listener") {
			off.mockImplementationOnce(() => {
				throw new Error("listener failed");
			});
		} else {
			off.mockImplementationOnce(() => runner.stop());
			await runner.takeAgent("one");
		}
		await runner.stop();
		expect(off).toHaveBeenCalledTimes(1);
		expect(second).toHaveBeenCalledTimes(1);
	});
}
