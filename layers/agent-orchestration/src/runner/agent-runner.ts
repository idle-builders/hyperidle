import { createLogger } from "@hyperidle/diagnostics";
import type { InboxRowView, UserRow, UserView } from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import {
	listSessions,
	loadHeldAgentRunnerKeys,
	loadMovedAwayAgentIds,
	markAgentRunnerKeyMovedAway,
	persistAgentRunnerKey,
	releaseAgentRunnerKey,
	type SessionReporter,
	stopSessionRun,
} from "@hyperidle/run-orchestration";
import type { RunnerDb } from "@hyperidle/runner-db";
import {
	cancelAllPendingForAgent,
	listSessionRequests,
	sessionRunRegistry,
} from "@hyperidle/session-requests";
import { type CoreDoor, DoorError } from "./core-door.js";
import { actOnInboxRow, NotYet, postFailureNotice } from "./inbox-work.js";
import { cleanupFinishedTaskWorktrees } from "./task-cleanup.js";

const logger = createLogger({ pkg: "agent-orchestration.runner" });

/** The statuses an agent is started from. */
const RUNNABLE_STATUSES: ReadonlySet<string> = new Set(["active", "idle"]);

/** Rows read per pass; a fuller inbox takes more passes. */
const INBOX_PAGE = 50;

export interface AgentRunnerDeps {
	readonly db: RunnerDb;
	/** Event bus for session_ended nudges, so a finishing session re-sweeps the agent's inbox. */
	readonly eventBus: EventBus;
	readonly door: CoreDoor;
	readonly sessionReporter?: SessionReporter;
	/** Run startup recovery with the stored keys before polling any inbox. */
	readonly beforePickup?: () => Promise<void>;
	/** The key of the person this computer belongs to; undefined until there is one. */
	readonly personKey: () => string | undefined;
	/** Hear `user:<agentId>` nudges — each new inbox row. Returns how to stop hearing them. */
	readonly subscribeInbox: (agentId: string, onNudge: () => void) => () => void;
}

export interface AgentRunner {
	/** The key this runner holds for an agent, for its tools to call the door with. */
	keyFor(agentId: string): string | undefined;
	/** All agent ids currently held by this runner. */
	heldAgentIds(): readonly string[];
	/** Agent ids that were 401'd — moved away; not re-taken until takeAgent() is called. */
	movedAwayAgentIds(): readonly string[];
	/** Take every agent this computer may hold and answer what waited for them. */
	start(): Promise<void>;
	/** Explicitly take a specific agent (clears moved-away). */
	takeAgent(agentId: string): Promise<void>;
	/** Stops taking work and waits for the passes under way. */
	stop(): Promise<void>;
}

/** Tries a failing row gets before the runner gives up on it and tells the people in its thread. */
const ROW_FAILURE_LIMIT = 3;

/**
 * The agents' runner on this computer. Persists taken keys across restarts (agent_runner_keys).
 * On a 401 the agent is marked moved-away and never re-taken on its own — only takeAgent() can
 * re-claim it. This prevents the ping-pong between two runners both trying to claim the same agent.
 */
export function createAgentRunner(deps: AgentRunnerDeps): AgentRunner {
	const keys = new Map<string, string>();
	const movedAway = new Set<string>();
	const unsubscribers = new Map<string, () => void>();
	const draining = new Map<string, Promise<void>>();
	const again = new Set<string>();
	/** Failed tries per row still being retried. */
	const rowFailures = new Map<string, number>();
	let timer: ReturnType<typeof setInterval> | undefined;
	let stopped = false;
	let starting: Promise<void> | undefined;
	let stopping: Promise<void> | undefined;
	const pending = new Set<Promise<void>>();

	function track(work: Promise<void>): Promise<void> {
		const tracked = work.finally(() => pending.delete(tracked));
		pending.add(tracked);
		return tracked;
	}

	/** Persist a newly taken key. Best-effort — a failure only means no reuse after restart. */
	async function persistKey(agentId: string, key: string): Promise<void> {
		// A late 401 from the old key must see the rotation even if shutdown skips activation.
		if (keys.has(agentId)) keys.set(agentId, key);
		try {
			await persistAgentRunnerKey(deps.db, agentId, key);
		} catch (err) {
			logger.warn("could not persist agent key; it will not survive restart", {
				agentId,
				error: err instanceof Error ? err.message : String(err),
			});
		}
	}

	/**
	 * Mark an agent as moved-away in the db.
	 * `failedKey` is the key that received the 401; each write is guarded by checking the
	 * key is still the failed one, so a concurrent takeAgent() cannot have its row marked
	 * moved-away or its sessions stopped.
	 */
	async function markMovedAway(agentId: string, failedKey: string): Promise<void> {
		movedAway.add(agentId);
		const now = new Date().toISOString();
		const stillFailed = () => keys.get(agentId) === failedKey;
		try {
			await markAgentRunnerKeyMovedAway(deps.db, agentId);
		} catch (err) {
			logger.warn("could not mark agent moved-away in db", {
				agentId,
				error: err instanceof Error ? err.message : String(err),
			});
		}
		if (!stillFailed()) return;
		try {
			const n = await cancelAllPendingForAgent(deps.db, agentId, now);
			if (n > 0) logger.info("cancelled pending runs for moved-away agent", { agentId, n });
		} catch (err) {
			logger.warn("could not cancel pending runs for moved-away agent", {
				agentId,
				error: err instanceof Error ? err.message : String(err),
			});
		}
		if (!stillFailed()) return;
		// Stop live harness sessions so they don't continue with an invalidated key.
		try {
			const live = await listSessions(deps.db, {
				agentIds: [agentId],
				state: "active",
				limit: 1000,
			});
			for (const session of live) {
				await stopSessionRun(deps.db, deps.eventBus, session.id, (sid) =>
					sessionRunRegistry.abort(sid, "stop"),
				);
			}
			if (live.length > 0)
				logger.info("stopped live sessions for moved-away agent", { agentId, n: live.length });
		} catch (err) {
			logger.warn("could not stop live sessions for moved-away agent", {
				agentId,
				error: err instanceof Error ? err.message : String(err),
			});
		}
	}

	function activateAgent(agentId: string, key: string): void {
		if (stopped) return;
		// Another take may have subscribed while this one was waiting on the server.
		if (keys.has(agentId)) dropAgent(agentId);
		if (stopped) return;
		keys.set(agentId, key);
		movedAway.delete(agentId);
		const unsubscribe = deps.subscribeInbox(agentId, () => void drain(agentId));
		if (stopped) {
			unsubscribe();
			return;
		}
		unsubscribers.set(agentId, unsubscribe);
		void drain(agentId);
	}

	function dropAgent(agentId: string): void {
		keys.delete(agentId);
		detach(agentId);
	}

	function detach(id: string): void {
		const off = unsubscribers.get(id);
		unsubscribers.delete(id);
		try {
			off?.();
		} catch (error) {
			logger.warn("runner unsubscribe failed", { id, error: String(error) });
		}
	}

	function mayHold(agent: UserRow, personId: string, personTeamIds: ReadonlySet<string>): boolean {
		if (agent.kind !== "ai") return false;
		if (agent.role === "system") return false;
		if (!RUNNABLE_STATUSES.has(agent.status)) return false;
		// Directly assigned to this person.
		if (agent.ownerUserId === personId) return true;
		// Unowned: in one of the person's teams AND the person is that team's default runner.
		if (agent.ownerUserId === null)
			return agent.teams.some((t) => personTeamIds.has(t.id) && t.defaultRunnerId === personId);
		return false;
	}

	let taking: Promise<void> | null = null;
	/** One look at a time; a look asked for during one waits for it. */
	function takeAgents(): Promise<void> {
		if (!taking) taking = lookForAgents().finally(() => (taking = null));
		return taking;
	}

	async function lookForAgents(): Promise<void> {
		if (stopped) return;
		const personKey = deps.personKey();
		if (!personKey) return;
		const me = await deps.door.call<UserView>(personKey, "open_user", {});
		if (stopped || !(me.ok && me.data.user)) return;
		const personId = me.data.user.id;
		const personTeamIds = new Set<string>(me.data.user.teams.map((t) => t.id));
		const agents = await deps.door.call<UserRow[]>(personKey, "search_users", {
			kind: "ai",
			runs: true,
		});
		if (!agents.ok) return;
		for (const agent of agents.data) {
			if (stopped) return;
			// Already held by this runner.
			if (keys.has(agent.id)) continue;
			// Not eligible to hold.
			if (!mayHold(agent, personId, personTeamIds)) continue;
			// Was 401'd — moved away; takeAgent() must be called explicitly to reclaim.
			// If the agent has no key, the moved-away state is stale — the old key is gone.
			if (!agent.hasKey) movedAway.delete(agent.id);
			if (movedAway.has(agent.id)) continue;
			// Another runner holds it; don't fight for it.
			if (agent.hasKey === true) continue;
			const given = await deps.door.call<UserView>(personKey, "edit_user", {
				id: agent.id,
				key: "new",
			});
			if (!(given.ok && given.data.key)) continue;
			await persistKey(agent.id, given.data.key);
			if (stopped) return;
			activateAgent(agent.id, given.data.key);
		}
	}

	/** Act on one row. True when it is done with — acted on, or given up on after repeated failures. */
	async function tryRow(
		agentId: string,
		key: string,
		self: UserView,
		row: InboxRowView,
	): Promise<boolean> {
		try {
			await actOnInboxRow(deps, { key, self }, row);
			rowFailures.delete(row.id);
			return true;
		} catch (error) {
			if (error instanceof NotYet) return false;
			// The key was replaced elsewhere: the pass ends and the agent is taken again with a new one.
			if (error instanceof DoorError && error.status === 401) throw error;
			const count = (rowFailures.get(row.id) ?? 0) + 1;
			const detail = {
				agentId,
				rowId: row.id,
				reason: row.reason,
				attempt: count,
				error: error instanceof Error ? error.message : String(error),
			};
			if (count < ROW_FAILURE_LIMIT) {
				rowFailures.set(row.id, count);
				logger.error("inbox row failed; it is tried again on the next pass", detail);
				return false;
			}
			rowFailures.delete(row.id);
			logger.error("inbox row given up after repeated failures", detail);
			await postFailureNotice(deps, { key, self }, row).catch((e: unknown) => {
				logger.error("failure notice could not be posted", {
					agentId,
					rowId: row.id,
					error: e instanceof Error ? e.message : String(e),
				});
			});
			return true;
		}
	}

	async function workInbox(agentId: string): Promise<boolean> {
		for (;;) {
			const key = keys.get(agentId);
			if (!key || stopped) return false;
			const self = await deps.door.call<UserView>(key, "open_user", { unread: true });
			if (!self.ok) return false;
			const retiredRun = self.data.user?.run === true && self.data.user.status === "retired";
			const rows = self.data.inbox ?? [];
			let acted = 0;
			for (const row of rows) {
				if (stopped) return false;
				if (
					(retiredRun && row.reason !== "task_stop") ||
					(await tryRow(agentId, key, self.data, row))
				) {
					await deps.door.call(key, "edit_user", { id: agentId, inbox: { read: [row.id] } });
					acted++;
				}
			}
			// A page with nothing done is rows still failing or waiting: the next pass looks again.
			if (rows.length < INBOX_PAGE || acted === 0) {
				if (!retiredRun || acted !== rows.length) return false;
				const active = await listSessions(deps.db, {
					agentIds: [agentId],
					state: "active",
					limit: 1,
				});
				if (active.length > 0) return false;
				// Session teardown still needs the key to publish the final report and notes.
				const running = await listSessionRequests(deps.db, { status: "running" });
				return !running.some((request) => request.agentId === agentId);
			}
		}
	}

	async function cleanupTasks(agentId: string, key: string): Promise<void> {
		try {
			await cleanupFinishedTaskWorktrees(deps.db, agentId, deps.door, key);
		} catch (error) {
			logger.warn("cleanupFinishedTaskWorktrees failed", {
				agentId,
				error: error instanceof Error ? error.message : String(error),
			});
		}
	}

	/** One pass at a time per agent; a nudge during a pass asks for one more. */
	function drain(agentId: string): Promise<void> {
		if (stopped) return Promise.resolve();
		const running = draining.get(agentId);
		if (running) {
			again.add(agentId);
			return running;
		}
		const pass = (async () => {
			do {
				again.delete(agentId);
				// Snapshot the key before the pass so a concurrent takeAgent() can be detected.
				const keyAtPassStart = keys.get(agentId);
				let retired = false;
				try {
					retired = await workInbox(agentId);
				} catch (error) {
					if (error instanceof DoorError && error.status === 401) {
						// If takeAgent() updated the key concurrently, the new key is valid — run again
						// (honour any pending nudge that arrived while the old pass was running).
						if (keys.get(agentId) !== keyAtPassStart) continue;
						// The key was not rotated by us: mark moved-away and drop.
						// Never re-take on the sweep — only an explicit takeAgent() can reclaim it.
						// keyAtPassStart is always set when we reach here: workInbox early-exits
						// without throwing when the key is absent, so a 401 means the key was set.
						if (!keyAtPassStart) return;
						await markMovedAway(agentId, keyAtPassStart);
						// A concurrent takeAgent() may have updated the key while markMovedAway awaited.
						// Only drop if the key is still the one that failed.
						if (keys.get(agentId) === keyAtPassStart) dropAgent(agentId);
						return;
					}
					logger.error("inbox pass failed; the rows wait for the next one", {
						agentId,
						error: error instanceof Error ? error.message : String(error),
					});
					return;
				}
				// Best-effort cleanup: remove worktrees for tasks core says are finished.
				const key = keys.get(agentId);
				const cleanup = key && !stopped ? track(cleanupTasks(agentId, key)) : undefined;
				if (retired && key && key === keyAtPassStart) {
					await cleanup;
					const released = await releaseAgentRunnerKey(deps.db, agentId, key);
					if (released && keys.get(agentId) === key) dropAgent(agentId);
				}
			} while (again.has(agentId) && !stopped);
		})().finally(() => draining.delete(agentId));
		draining.set(agentId, pass);
		return pass;
	}

	async function sweep(): Promise<void> {
		if (stopped) return;
		await takeAgents();
		if (stopped) return;
		await Promise.all([...keys.keys()].map((agentId) => drain(agentId)));
	}

	const operations = {
		async start() {
			if (stopped) return;
			// Load persisted keys from previous run; reuse them without calling edit_user again.
			const stored = await loadHeldAgentRunnerKeys(deps.db);
			if (stopped) return;
			for (const row of stored) {
				if (stopped) return;
				if (!keys.has(row.agentId)) keys.set(row.agentId, row.agentKey);
			}
			if (stopped) return;
			// Also load moved-away set so we don't re-take them on the first sweep.
			const away = await loadMovedAwayAgentIds(deps.db);
			if (stopped) return;
			for (const agentId of away) {
				movedAway.add(agentId);
			}
			await deps.beforePickup?.();
			if (stopped) return;
			for (const [agentId, key] of [...keys]) {
				if (!unsubscribers.has(agentId)) activateAgent(agentId, key);
			}
			// When a session ends, re-sweep that agent's inbox: rows that waited while
			// the agent was busy (NotYet) may now be ready to queue.
			{
				const off = deps.eventBus.on("session_ended", (event) => {
					if (keys.has(event.agentId)) void drain(event.agentId);
				});
				unsubscribers.set("session_ended", off);
			}
			// A request can still hold a stream after its session ends, while it reports notes.
			// The agent waiting for the stream may be the task's new owner.
			unsubscribers.set(
				"agent_run_lifecycle_changed",
				deps.eventBus.on("agent_run_lifecycle_changed", () => {
					for (const agentId of keys.keys()) void drain(agentId);
				}),
			);
			await sweep();
			if (stopped) return;
			timer = setInterval(() => {
				void sweep().catch((error) => {
					logger.error("runner sweep failed", {
						error: error instanceof Error ? error.message : String(error),
					});
				});
			}, 30_000);
			timer.unref();
		},

		async takeAgent(agentId: string) {
			if (stopped) return;
			const personKey = deps.personKey();
			if (!personKey) throw new Error("no person key to take agent with");
			const given = await deps.door.call<UserView>(personKey, "edit_user", {
				id: agentId,
				key: "new",
			});
			if (!(given.ok && given.data.key)) {
				throw new Error(`takeAgent ${agentId}: server refused — ${JSON.stringify(given)}`);
			}
			await persistKey(agentId, given.data.key);
			if (stopped) return;
			activateAgent(agentId, given.data.key);
		},
	};

	return {
		keyFor: (agentId) => keys.get(agentId),
		heldAgentIds: () => [...keys.keys()],
		movedAwayAgentIds: () => [...movedAway],

		start: () => (starting ??= track(operations.start())),
		takeAgent: (agentId) => track(operations.takeAgent(agentId)),

		stop() {
			if (stopping) return stopping;
			stopped = true;
			clearInterval(timer);
			timer = undefined;
			stopping = Promise.resolve().then(async () => {
				while (pending.size > 0 || draining.size > 0 || taking) {
					await Promise.allSettled([...pending, ...draining.values(), ...(taking ? [taking] : [])]);
				}
			});
			for (const id of unsubscribers.keys()) detach(id);
			return stopping;
		},
	};
}
