/**
 * The agents' runner as its own program. Talks to the HyperIdle server over
 * real HTTP (actions) and WebSocket (inbox nudges). Owns its own runner-db
 * and an HTTP server for the MCP tool bridge.
 */

import * as fs from "node:fs";
import * as net from "node:net";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import { type ServerType, serve } from "@hono/node-server";
import type { AgentExecutionBoot } from "@hyperidle/agent-execution";
import {
	type ActionToolDeclaration,
	type AgentRunner,
	actionToolsThroughDoor,
	buildRunOrchestrationComposition,
	createAgentRunner,
	createCoreDoor,
	createGitRunner,
	deletePendingReport,
	loadPendingReports,
	moveOldAgentSpaces,
	persistPendingReport,
	recordPendingReportFailure,
	type SessionReportInput,
} from "@hyperidle/agent-orchestration";
import { createLogger } from "@hyperidle/diagnostics";
import type {
	ActionResult,
	DocumentRow,
	DocumentView,
	ThreadView,
	UserView,
} from "@hyperidle/domain-model";
import {
	DOCUMENT_ACTIONS,
	PLATFORM_ACTIONS,
	TASK_ACTIONS,
	THREAD_ACTIONS,
	USER_ACTIONS,
	versionFits,
} from "@hyperidle/domain-model";
import { type AgentRunAdmissionFailureCode, EventBus, PendingWork } from "@hyperidle/event-bus";
import { applyRunnerMigrations, createPgliteRunnerDb, type RunnerDb } from "@hyperidle/runner-db";
import { Hono } from "hono";
import { WebSocket } from "ws";
import { createPendingReportRetrier } from "./pending-report-retrier.js";

export class RunnerVersionMismatch extends Error {}

export interface StartRunnerDeps {
	/** The server this runner talks to. */
	readonly serverUrl: string;
	/** The API key this person uses to identify themselves to the server. */
	readonly personKey: string;
	/** Directory where the runner stores its PGlite database and logs. */
	readonly dataDir: string;
	/** The agent-execution boot to use. Caller is responsible for the lifecycle. */
	readonly agentExecution: AgentExecutionBoot;
	/**
	 * The free port the caller resolved for the MCP bridge server. Must match the
	 * port in the `mcpBaseUrl` that agentExecution was booted with.
	 */
	readonly mcpPort: number;
	/**
	 * Optional: called when an agent's account has trouble (signed out, quota, etc.)
	 * so the host can show a desktop notice. Called at most once per agent per episode.
	 */
	readonly notifyDesktop?: (text: string) => void;
	/**
	 * Optional: the desktop/runner's own version. When provided, it is compared against
	 * the server's version at startup; a mismatch sends a notice and aborts.
	 */
	readonly clientVersion?: string;
	// @lore: test-only injection — caller owns the lifecycle; stop() skips close; avoids per-test PGlite migrations.
	readonly _runnerDb?: RunnerDb;
}

export interface RunnerHandle {
	/** Explicitly take a specific agent (clears moved-away). */
	takeAgent(agentId: string): Promise<void>;
	/** All agent ids currently held by this runner. */
	heldAgentIds(): readonly string[];
	/** Agent ids that were 401'd — moved away. */
	movedAwayAgentIds(): readonly string[];
	/** Start the runner (take agents, begin sweeping). No-op if already started. */
	start(): Promise<void>;
	/** Stop the runner and clean up. */
	stop(): Promise<void>;
}

const logger = createLogger({ pkg: "runner" });

/** Resolve a free loopback port. Used by callers that must boot agentExecution before calling startRunner. */
export function resolveFreePort(): Promise<number> {
	return new Promise<number>((resolve, reject) => {
		const probe = net.createServer();
		probe.once("error", reject);
		probe.listen(0, "127.0.0.1", () => {
			const addr = probe.address();
			const port = typeof addr === "object" && addr !== null ? addr.port : 0;
			probe.close((err) => (err ? reject(err) : resolve(port)));
		});
	});
}

// @lore: runner migrations path — HYPERIDLE_RUNNER_DRIZZLE_DIR set by main.ts; in packaged app → Resources/runner-drizzle; in Node.js walks up __dirname.
function resolveMigrationsFolder(): string {
	const envDir = process.env.HYPERIDLE_RUNNER_DRIZZLE_DIR;
	if (envDir) return envDir;
	const Dirname =
		typeof __dirname === "string" ? __dirname : path.dirname(fileURLToPath(import.meta.url));
	// From dist/ or src/ up to the package root (applications/runner), then to the repo root.
	return path.resolve(Dirname, "..", "..", "..", "framework", "runner-db", "drizzle");
}

/** Build the full action catalog from domain-model declarations. */
function buildActionCatalog(): readonly ActionToolDeclaration[] {
	return Object.values({
		...DOCUMENT_ACTIONS,
		...TASK_ACTIONS,
		...THREAD_ACTIONS,
		...USER_ACTIONS,
		...PLATFORM_ACTIONS,
	}).map((decl) => ({
		name: decl.name,
		description: decl.sentence,
		inputSchema: decl.input,
	}));
}

/** Connect as a held agent for inbox nudges, or as the person for runner presence. */
function createRunnerSocket(serverUrl: string) {
	return (key: string, agentId?: string, onNudge?: () => void): (() => void) => {
		const wsBase = serverUrl.replace(/^http/, "ws");
		let ws: WebSocket | null = null;
		let disposed = false;
		let pingTimer: ReturnType<typeof setInterval> | undefined;
		// @lore: unref reconnect timer — keeps the event loop from hanging after stop(); timer still fires if the process is otherwise live.
		let reconnectTimer: ReturnType<typeof setTimeout> | undefined;
		let fetchAbort: AbortController | undefined;
		let retryDelayMs = 1_000;

		function scheduleReconnect(): void {
			if (disposed) return;
			const delay = retryDelayMs;
			retryDelayMs = Math.min(retryDelayMs * 2, 30_000);
			reconnectTimer = setTimeout(connect, delay);
			if (reconnectTimer.unref) reconnectTimer.unref();
		}

		function connect(): void {
			if (disposed) return;
			// Get a WS upgrade token for this identity.
			fetchAbort = new AbortController();
			fetch(`${serverUrl}/api/auth/ws-token`, {
				method: "POST",
				headers: { "X-API-Key": key },
				signal: fetchAbort.signal,
			})
				.then((res) => {
					if (!res.ok) {
						logger.warn("ws-token request failed; will retry with backoff", {
							agentId,
							status: res.status,
						});
						scheduleReconnect();
						return null;
					}
					return res.json() as Promise<{ token?: string }>;
				})
				.then((json) => {
					if (disposed || !json?.token) return;
					const presence = agentId === undefined ? "&runner=1" : "";
					const sock = new WebSocket(
						`${wsBase}/api/ws?token=${encodeURIComponent(json.token)}${presence}`,
					);
					ws = sock;
					sock.on("open", () => {
						if (disposed) return;
						// Connected — reset backoff.
						retryDelayMs = 1_000;
						if (agentId) sock.send(JSON.stringify({ type: "subscribe", topic: `user:${agentId}` }));
						// Keep-alive ping every 30 s.
						pingTimer = setInterval(() => {
							if (sock.readyState === WebSocket.OPEN) sock.ping();
						}, 30_000);
						if (pingTimer.unref) pingTimer.unref();
						// @lore: catch-up drain — activateAgent polls before the WS is open; any row that arrived while connecting is missed until the 30 s sweep without this nudge.
						onNudge?.();
					});
					sock.on("message", (data) => {
						if (disposed) return;
						try {
							const msg = JSON.parse(String(data)) as {
								type?: string;
								topic?: string;
							};
							if (msg.type === "update" && msg.topic === `user:${agentId}`) {
								onNudge?.();
							}
						} catch {
							// ignore non-JSON
						}
					});
					sock.on("close", () => {
						clearInterval(pingTimer);
						ws = null;
						scheduleReconnect();
					});
					sock.on("error", () => {
						// close event follows; nothing to do here.
					});
				})
				.catch((err: unknown) => {
					if (disposed) return; // aborted on dispose — normal shutdown, no retry needed
					logger.warn("ws-token fetch failed; will retry with backoff", {
						agentId,
						error: err instanceof Error ? err.message : String(err),
					});
					scheduleReconnect();
				});
		}

		connect();

		return (): void => {
			disposed = true;
			fetchAbort?.abort();
			clearTimeout(reconnectTimer);
			clearInterval(pingTimer);
			ws?.terminate();
			ws = null;
		};
	};
}

/** Start the runner program. Returns a handle to manage it. */
export async function startRunner(deps: StartRunnerDeps): Promise<RunnerHandle> {
	// Boot runner-db — use injected handle (test) or create our own (production).
	let ownedRunnerDbHandle: { close(): Promise<void> } | undefined;
	let runnerDb: RunnerDb;
	if (deps._runnerDb) {
		runnerDb = deps._runnerDb;
	} else {
		const runnerDbDir = path.join(deps.dataDir, "runner-pg");
		fs.mkdirSync(runnerDbDir, { recursive: true });
		const migrationsFolder = resolveMigrationsFolder();
		await applyRunnerMigrations(runnerDbDir, migrationsFolder);
		const created = await createPgliteRunnerDb(runnerDbDir);
		ownedRunnerDbHandle = created;
		runnerDb = created.db;
	}
	try {
		await moveOldAgentSpaces(runnerDb);
	} catch (error) {
		await ownedRunnerDbHandle?.close();
		throw error;
	}

	// Use the caller-provided MCP bridge port (must match agentExecution's mcpBaseUrl).
	const mcpPort = deps.mcpPort;
	const agentExecution = deps.agentExecution;

	// Runner's own MCP bridge HTTP server.
	// @lore: bridge /api prefix — mountMcpRouter places routes at /mcp/:token; config URLs use /api/mcp/:token; sub-router at /api aligns the paths.
	const bridgeApp = new Hono();
	const bridgeApi = new Hono();
	agentExecution.mountMcpRouter(bridgeApi);
	bridgeApp.route("/api", bridgeApi);

	const bridgeServer: ServerType = serve({
		fetch: bridgeApp.fetch,
		port: mcpPort,
		hostname: "127.0.0.1",
	});
	await new Promise<void>((resolve, reject) => {
		if (bridgeServer.listening) {
			resolve();
			return;
		}
		function settle(err?: Error): void {
			bridgeServer.removeListener("listening", onListen);
			bridgeServer.removeListener("error", onErr);
			err ? reject(err) : resolve();
		}
		function onListen(): void {
			settle();
		}
		function onErr(e: Error): void {
			settle(e);
		}
		bridgeServer.once("listening", onListen);
		bridgeServer.once("error", onErr);
	});

	// Real network door.
	const apiBase = `${deps.serverUrl.replace(/\/$/, "")}/api`;
	const door = createCoreDoor((req: Request) => fetch(req), apiBase);
	const reportDoor = createCoreDoor(
		(req) => fetch(req, { signal: AbortSignal.timeout(5_000) }),
		apiBase,
	);

	const connectRunnerSocket = createRunnerSocket(deps.serverUrl);
	let disconnectPresence: (() => void) | undefined;
	const unsubscribers = new Map<string, () => void>();

	// Recovery can record reports before the runner loads its persisted agent keys.
	let runner: AgentRunner | undefined;

	// Build the action catalog from domain-model declarations; tools call the door as the agent.
	// @lore: runner action catalog — built from domain-model declarations; every action goes through the door to the server.
	const catalog = buildActionCatalog();
	const coreTools = actionToolsThroughDoor(catalog, door, (id) => runner?.keyFor(id));

	// Document tools call the door as the session's agent, carrying the run context header.
	const editDocument = (
		caller: {
			readonly actor: string;
			readonly sessionId: string;
			readonly taskId: string | null;
			readonly threadId: string | null;
		},
		input: unknown,
	): Promise<ActionResult<DocumentView>> => {
		const key = runner?.keyFor(caller.actor);
		if (!key)
			return Promise.resolve({
				ok: false as const,
				problems: [{ code: "no_key" as const, message: "This agent has no key on this runner." }],
			});
		return door.call<DocumentView>(key, "edit_document", input, {
			sessionId: caller.sessionId,
			taskId: caller.taskId,
			threadId: caller.threadId,
		});
	};

	const searchDocuments = (
		caller: { readonly actor: string },
		input: unknown,
	): Promise<ActionResult<readonly DocumentRow[]>> => {
		const key = runner?.keyFor(caller.actor);
		if (!key)
			return Promise.resolve({
				ok: false as const,
				problems: [{ code: "no_key" as const, message: "This agent has no key on this runner." }],
			});
		return door.call<readonly DocumentRow[]>(key, "search_documents", input);
	};

	// Run orchestration runtime: the session-request poller that runs agent sessions.
	// Uses runner-db only — no core DB needed here.
	const eventBus = new EventBus();
	const notices = new PendingWork();

	/** What a person reads when a run could not start, by failure code. */
	const ADMISSION_FAILURE_REASON: Record<AgentRunAdmissionFailureCode, string> = {
		TARGET_AGENT_NOT_RUNNABLE: "It is switched off right now.",
		// Generic fallback when no specific errorMessage is available.
		PROVISIONING_FAILED: "It could not start due to a configuration or infrastructure error.",
	};

	// When a run permanently fails (retries exhausted or won't-fix-itself), the agent
	// posts a short note in the conversation or task so the person knows what happened.
	const offPermanentFailure = eventBus.on("run_failed_permanently", (event) => {
		const { agentId, sourceId, sourceKind, taskId, failureReason, threadId } = event;
		const key = runner?.keyFor(agentId);
		if (!key) return;

		notices.track(
			(async () => {
				try {
					const selfResult = await door.call<UserView>(key, "open_user", {});
					const displayName = selfResult.ok ? (selfResult.data.user?.name ?? agentId) : agentId;
					const text = `${displayName} could not finish. ${failureReason}`;

					if (sourceKind === "assistant" && threadId !== null) {
						await door.call(key, "send_message", {
							threadId,
							clientKey: `rfp:${sourceId}:${agentId}`,
							text,
						});
					} else if (sourceKind === "task" && taskId !== null) {
						logger.warn("run permanently failed for task", { agentId, taskId, failureReason });
					}
				} catch (err) {
					logger.warn("could not post run-failed-permanently notice", {
						agentId,
						sourceKind,
						threadId,
						error: err instanceof Error ? err.message : String(err),
					});
				}
			})(),
		);
	});

	const offAdmissionFailure = eventBus.on("agent_run_admission_failed", (event) => {
		const { agentId, threadId, taskId, sourceKind, failureCode, sourceId, errorMessage } = event;
		const key = runner?.keyFor(agentId);
		if (!key) return;

		if (taskId !== null && sourceKind === "task") {
			logger.warn("agent run refused admission for task", {
				agentId,
				taskId,
				failureCode,
			});
			return;
		}

		if (threadId !== null && sourceKind === "assistant") {
			// Post a notice only when the thread has at least one human member;
			// an agent-only thread has nobody to tell and posting would wake other agents.
			notices.track(
				(async () => {
					try {
						const threadResult = await door.call<ThreadView>(key, "open_thread", { id: threadId });
						if (!threadResult.ok) return;
						const hasHumans = threadResult.data.members.some((m) => !m.isAgent);
						if (!hasHumans) return;
						const selfResult = await door.call<UserView>(key, "open_user", {});
						const displayName = selfResult.ok ? (selfResult.data.user?.name ?? agentId) : agentId;
						await door.call(key, "send_message", {
							threadId,
							clientKey: `raf:${sourceId}:${agentId}`,
							text: `${displayName} could not start. ${failureCode === "PROVISIONING_FAILED" && errorMessage ? errorMessage : ADMISSION_FAILURE_REASON[failureCode]}`,
						});
					} catch (err) {
						logger.warn("could not post admission-failed notice", {
							agentId,
							threadId,
							error: err instanceof Error ? err.message : String(err),
						});
					}
				})(),
			);
			return;
		}

		logger.warn("agent run refused admission", {
			agentId,
			sourceKind,
			sourceId,
			failureCode,
		});
	});

	const REPORT_RETRY_INTERVAL_MS = 10_000;
	const retrier = createPendingReportRetrier(
		{
			load: () => loadPendingReports(runnerDb),
			keyFor: (agentId) => runner?.keyFor(agentId),
			send: trySendReport,
			remove: (sequence) => deletePendingReport(runnerDb, sequence),
			recordFailure: (sequence, attemptCount) =>
				recordPendingReportFailure(runnerDb, sequence, attemptCount),
		},
		REPORT_RETRY_INTERVAL_MS,
		(err) => {
			logger.error("could not retry session reports", {
				error: err instanceof Error ? err.message : String(err),
			});
		},
	);

	const composition = buildRunOrchestrationComposition({
		harnessRuntime: agentExecution.adapters.harnessRuntime,
		returnStatusTool: agentExecution.adapters.returnStatusTool,
		actionTools: () => coreTools,
		editDocument,
		searchDocuments,
		reportSession: async ({ agentId, sessionId, ...payload }) => {
			try {
				await persistPendingReport(runnerDb, sessionId, agentId, JSON.stringify(payload));
			} catch (err: unknown) {
				// @lore: runner is stopping — PGlite closed before this in-flight run finished its cleanup; drop the report rather than surface an unhandled rejection.
				logger.warn("session report persist failed; runner stopping", {
					agentId,
					sessionId,
					errorName: err instanceof Error ? err.name : typeof err,
				});
				return;
			}
			if (runner?.keyFor(agentId)) await retrier.trigger();
		},
		onAccountTrouble: deps.notifyDesktop
			? (agentId, reason) => {
					deps.notifyDesktop?.(`An agent is paused — ${reason}`);
					logger.warn("account trouble paused agent", { agentId, reason });
				}
			: undefined,
	});
	const runtimeDeps = composition.runtimeDeps(runnerDb, eventBus, {
		runtime: {
			db: runnerDb,
			eventBus,
			adapterPool: agentExecution.adapters.pool,
			gitRunnerFactory: (repo) => createGitRunner(repo),
		},
	});
	const startup = new AbortController();
	let runRuntime: Awaited<ReturnType<typeof composition.startRuntime>> | undefined;

	async function startRuntimeBeforePickup(): Promise<void> {
		if (startup.signal.aborted) return;
		const ports = runtimeDeps.ports;
		if (!ports) throw new Error("Runner orchestration ports missing");
		const requests = ports.sessionRequests;
		runRuntime = await composition.startRuntime({
			...runtimeDeps,
			ports: {
				...ports,
				sessionRequests: {
					...requests,
					async claimSessionRequest(db, selector, options) {
						// Runtime boot has now persisted any reports from crash recovery.
						await retrier.start();
						const skipRequestIds = "next" in selector ? [...(selector.skipRequestIds ?? [])] : [];
						while (!startup.signal.aborted) {
							const request = await requests.claimSessionRequest(
								db,
								"next" in selector ? { ...selector, skipRequestIds } : selector,
								options,
							);
							if (!request?.claimToken) return request;
							let dispatch = false;
							try {
								const pending = await loadPendingReports(db);
								const sessionIds = pending
									.filter((report) => report.agentId === request.agentId)
									.map((report) => report.sessionId);
								const knownSessionId = request.serverSessionId ?? request.sessionId;
								// A crash before admission can leave a reserved session without a
								// sessionId on the request. The next dispatch would adopt that session.
								const parked = knownSessionId
									? sessionIds.includes(knownSessionId)
									: sessionIds.length > 0 &&
										!!(await db.query.sessions.findFirst({
											where: (session, { and, eq, inArray }) =>
												and(eq(session.requestId, request.id), inArray(session.id, sessionIds)),
										}));
								dispatch = !(parked || startup.signal.aborted);
								if (dispatch) return request;
							} finally {
								if (!dispatch) await requests.releaseClaim(db, request.id, request.claimToken);
							}
							if ("id" in selector) return null;
							skipRequestIds.push(request.id);
						}
						return null;
					},
				},
			},
		});
	}

	// Agent runner — forward reference: keyFor is called inside subscribeInbox which is
	// invoked only after runner is fully initialized (activateAgent sets the key first).
	runner = createAgentRunner({
		db: runnerDb,
		eventBus,
		door,
		sessionReporter: runtimeDeps.ports?.sessionReporter,
		beforePickup: startRuntimeBeforePickup,
		personKey: () => deps.personKey,
		subscribeInbox: (agentId, onNudge) => {
			const key = runner?.keyFor(agentId);
			if (!key) {
				// Key not yet known — no WS listener until next activation.
				return (): void => undefined;
			}
			const off = connectRunnerSocket(key, agentId, onNudge);
			unsubscribers.set(agentId, off);
			return () => {
				off();
				unsubscribers.delete(agentId);
			};
		},
	});

	async function trySendReport(
		input: SessionReportInput,
		key: string,
		reportId: string,
	): Promise<boolean> {
		const { agentId, sessionId, ...rest } = input;
		try {
			const result = await reportDoor.call(key, "edit_session", {
				id: sessionId,
				reportId,
				...rest,
			});
			if (result.ok) return true;
			// 4xx — permanent rejection; log and treat as delivered so it is not retried forever.
			logger.warn("edit_session report permanently refused; dropping", {
				agentId,
				sessionId,
				state: input.state,
				problems: result.problems,
			});
			return true;
		} catch (err: unknown) {
			logger.error("edit_session report failed", {
				agentId,
				sessionId,
				state: input.state,
				errorName: err instanceof Error ? err.name : typeof err,
				errorMessage: err instanceof Error ? err.message : String(err),
			});
		}
		return false;
	}

	let startPromise: Promise<void> | undefined;
	let stopPromise: Promise<void> | undefined;

	async function doStart(): Promise<void> {
		// @lore: version check before connecting — mismatch sends a plain notice and aborts cleanly instead of crashing with confusing validation errors.
		if (deps.clientVersion) {
			try {
				const healthUrl = `${deps.serverUrl.replace(/\/$/, "")}/api/health`;
				const res = await fetch(healthUrl, { signal: startup.signal });
				if (res.ok) {
					const body = (await res.json()) as { version?: string };
					if (startup.signal.aborted) return;
					if (body.version && !versionFits(deps.clientVersion, body.version)) {
						const msg = `Please update HyperIdle to work with this server. (runner: ${deps.clientVersion}, server: ${body.version})`;
						deps.notifyDesktop?.(msg);
						throw new RunnerVersionMismatch(msg);
					}
				}
			} catch (err) {
				if (startup.signal.aborted) return;
				if (err instanceof RunnerVersionMismatch) throw err;
				// Health check failed — proceed; a later action will surface the error naturally.
				logger.warn("version pre-check skipped: health unreachable", {
					error: err instanceof Error ? err.message : String(err),
				});
			}
		}
		if (startup.signal.aborted) return;
		await runner?.start();
		if (startup.signal.aborted) return;
		disconnectPresence = connectRunnerSocket(deps.personKey);
	}

	async function shutdown() {
		startup.abort();
		offPermanentFailure();
		offAdmissionFailure();
		const drainReports = retrier.stop();
		disconnectPresence?.();
		await runner?.stop();
		await runRuntime?.dispose();
		await Promise.all([drainReports, notices.drain(), startPromise?.catch(() => undefined)]);
		disconnectPresence?.();
		disconnectPresence = undefined;
		// agentExecution is caller-owned; the caller disposes it after stop().
		for (const off of unsubscribers.values()) off();
		unsubscribers.clear();
		await new Promise<void>((resolve, reject) => {
			bridgeServer.close((err) => (err ? reject(err) : resolve()));
			if (
				"closeIdleConnections" in bridgeServer &&
				typeof bridgeServer.closeIdleConnections === "function"
			) {
				bridgeServer.closeIdleConnections();
			}
		});
		await ownedRunnerDbHandle?.close();
	}

	function start(): Promise<void> {
		if (startup.signal.aborted) return Promise.resolve();
		startPromise ??= doStart();
		return startPromise;
	}

	return {
		takeAgent: async (agentId) => {
			if (stopPromise || startup.signal.aborted) return;
			await start();
			if (startup.signal.aborted) return;
			await runner?.takeAgent(agentId);
			if (stopPromise || startup.signal.aborted) return;
			await retrier.trigger();
		},
		heldAgentIds: () => runner?.heldAgentIds() ?? [],
		movedAwayAgentIds: () => runner?.movedAwayAgentIds() ?? [],
		start,
		stop() {
			stopPromise ??= shutdown();
			return stopPromise;
		},
	};
}
