/**
 * OpenCodeServeAdapter — drives `opencode serve --port 0` (HTTP serve mode).
 *
 * The serve protocol keeps a long-lived HTTP server and supports delivering
 * messages into a running session via POST /session/{id}/prompt_async —
 * the feature `opencode run` cannot provide.
 *
 * API: OpenCode stable HTTP API.
 *   Session create:  POST /session?directory={path}
 *   Send prompt:     POST /session/{id}/prompt_async?directory={path}
 *   Event stream:    GET  /event?directory={path}  (global SSE, filter by sessionID)
 *   Abort:           POST /session/{id}/abort?directory={path}
 *
 * Done detection: session.idle event (per sessionID); session.error → done.
 * Return gate:    in-process (same pattern as CodexAppServerAdapter).
 */

import type { ChildProcess } from "node:child_process";
import { spawn } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import type {
	HarnessAdapter,
	HarnessCapabilities,
	HarnessEvent,
	SessionConfig,
	SessionHandle,
	SessionResult,
	SessionResumeConfig,
} from "@hyperidle/harness-protocol";

export type { OpenCodeServeAdapterDeps };

/** Return gate config — present when SessionConfig.returnHook is set. */
interface ReturnGate {
	readonly bridgeToken: string;
	readonly mcpUrl: string;
	readonly forceBudget: number;
	readonly fetchFn: typeof globalThis.fetch;
}

interface ServeServer {
	readonly child: ChildProcess;
	readonly ready: Promise<string>;
	readonly signal: AbortSignal;
	activeSessions: number;
	close(error: Error): void;
}

interface ServeSession {
	server: ServeServer;
	serverUrl: string;
	eventStreamClosed: boolean;
	readonly opcodeSessionId: string;
	/** The sandbox directory this session runs in (passed as ?directory= on every call). */
	readonly sandboxPath: string;
	done: boolean;
	/** True when the session ended abnormally (server crash, SSE abort, or model/API error). */
	crashed: boolean;
	readonly events: HarnessEvent[];
	notifyStream: (() => void) | null;
	stopPromise?: Promise<SessionResult>;
	readonly returnGate?: ReturnGate;
	gateForceCount: number;
	answerTurn: number;
	readonly configSessionId: string;
	readonly modelTier: SessionConfig["modelTier"];
	sseAbort: AbortController;
	/** messageIDs confirmed to be from the assistant role. */
	readonly assistantMessageIds: Set<string>;
	/** Latest full text per text-part ID (text parts carry cumulative text). */
	readonly latestPartText: Map<string, string>;
	/** Part IDs for which a tool_call event has already been emitted. */
	readonly emittedToolPartIds: Set<string>;
	/** Parsed selected model — passed on every prompt_async so steer/force never falls back to the user's default. */
	readonly parsedModel?: { readonly id: string; readonly providerID: string };
	/** True while the run waits on an answer: an idle session stays open. */
	readonly holdOpen?: () => boolean;
	/** The session went idle and is held open, waiting for `deliver` to prompt it again. */
	held: boolean;
	reconnecting: boolean;
	dispatchingAnswer: boolean;
}

/** Injectable dependencies (for unit tests). */
interface OpenCodeServeAdapterDeps {
	readonly spawnFn?: typeof spawn;
	readonly killFn?: (pid: number, signal: NodeJS.Signals) => void;
	readonly fetchFn?: typeof globalThis.fetch;
	/** Override the per-adapter XDG config dir (for tests). */
	readonly xdgConfigHome?: string;
	/** Max ms to wait for the abort POST before giving up (default 2000). */
	readonly abortTimeoutMs?: number;
}

let nextSessionSeq = 1;

/** Parse "openrouter/z-ai/glm-4.7-flash" → {providerID: "openrouter", id: "z-ai/glm-4.7-flash"}. */
function parseModel(selectedModel?: string): { id: string; providerID: string } | undefined {
	if (!selectedModel) return undefined;
	const slashIdx = selectedModel.indexOf("/");
	if (slashIdx <= 0) return undefined;
	return {
		providerID: selectedModel.slice(0, slashIdx),
		id: selectedModel.slice(slashIdx + 1),
	};
}

/**
 * Map a message.part.updated part to a HarnessEvent.
 * Returns null if the part should not emit an event (wrong role, no new content, duplicate tool).
 *
 * @lore: cumulative text parts — diff against last seen per part id to emit deltas; only assistant messages emit text to avoid echoing user prompts
 */
function parsePartEvent(session: ServeSession, part: Record<string, unknown>): HarnessEvent | null {
	const partId = typeof part.id === "string" ? part.id : "";
	const messageId = typeof part.messageID === "string" ? part.messageID : "";

	if (part.type === "text") {
		// Only emit text from assistant messages — user prompts appear as text parts too.
		if (!(messageId && session.assistantMessageIds.has(messageId))) return null;
		const text = typeof part.text === "string" ? part.text : "";
		const prev = session.latestPartText.get(partId) ?? "";
		if (text.length <= prev.length) return null;
		const delta = text.slice(prev.length);
		session.latestPartText.set(partId, text);
		return { type: "completion", text: delta };
	}

	if (part.type === "tool") {
		// Emit once per tool part (state may update multiple times: pending → running → completed).
		if (session.emittedToolPartIds.has(partId)) return null;
		session.emittedToolPartIds.add(partId);
		const state = part.state as Record<string, unknown> | undefined;
		const toolName = typeof part.tool === "string" ? part.tool : "unknown";
		const args =
			state?.input !== null && typeof state?.input === "object"
				? (state.input as Record<string, unknown>)
				: {};
		return { type: "tool_call", toolName, args };
	}

	return null;
}

export class OpenCodeServeAdapter implements HarnessAdapter {
	private readonly spawnFn: typeof spawn;
	private readonly killFn: (pid: number, signal: NodeJS.Signals) => void;
	private readonly fetchFn: typeof globalThis.fetch;
	private readonly sessions = new Map<string, ServeSession>();
	/** Persists gateForceCount after a session is removed from this.sessions. */
	private readonly forceReturnCounts = new Map<string, number>();

	// Shared serve process for this adapter instance
	private server?: ServeServer;
	private readonly xdgConfigHome: string;
	private readonly abortTimeoutMs: number;

	constructor(deps?: OpenCodeServeAdapterDeps) {
		this.spawnFn = deps?.spawnFn ?? spawn;
		this.killFn = deps?.killFn ?? ((pid, signal) => process.kill(pid, signal));
		this.fetchFn = deps?.fetchFn ?? globalThis.fetch.bind(globalThis);
		this.abortTimeoutMs = deps?.abortTimeoutMs ?? 2_000;

		// @lore: XDG_CONFIG_HOME isolates opencode config — prevents user's global ~/.config/opencode plugins from loading into sessions
		this.xdgConfigHome =
			deps?.xdgConfigHome ?? fs.mkdtempSync(path.join(os.tmpdir(), "hyperidle-opencode-xdg-cfg-"));
	}

	startSession(config: SessionConfig): Promise<SessionHandle> {
		return this.openSession(config, config.instruction?.trim() || "proceed");
	}

	/**
	 * Prompt an opencode session that already exists — the serve process that ran
	 * it may be gone (crash, restart, kill). opencode keeps the session on disk,
	 * so a new serve process continues the same conversation.
	 */
	resumeSession(
		nativeSessionId: string,
		message: string,
		config: SessionResumeConfig,
	): Promise<SessionHandle> {
		return this.openSession(
			{ ...config, sessionId: `resume:${nativeSessionId}` },
			message,
			nativeSessionId,
		);
	}

	getNativeSessionId(handle: SessionHandle): string | undefined {
		return this.sessions.get(handle.sessionId)?.opcodeSessionId;
	}

	/** Send `text` to a new opencode session, or to `existingSessionId`, and follow its events. */
	private async openSession(
		config: Pick<
			SessionConfig,
			"sandboxPath" | "selectedModel" | "returnHook" | "holdOpen" | "modelTier"
		> & {
			readonly sessionId: string;
		},
		text: string,
		existingSessionId?: string,
	): Promise<SessionHandle> {
		// @lore: shared server lifetime — a pending start holds a slot before its first await
		const server = this.ensureServer();
		server.activeSessions++;
		const sessionId = `opencode-serve-${nextSessionSeq++}`;
		const sseAbort = new AbortController();
		try {
			const serverUrl = await server.ready;
			server.signal.throwIfAborted();
			const params = new URLSearchParams({ directory: config.sandboxPath });

			let opcodeSessionId = existingSessionId;
			if (!opcodeSessionId) {
				const createRes = await this.fetchFn(`${serverUrl}/session?${params}`, {
					method: "POST",
					headers: { "Content-Type": "application/json" },
					body: "{}",
					signal: server.signal,
				});
				if (!createRes.ok) {
					throw new Error(`opencode /session create failed: ${createRes.status}`);
				}
				opcodeSessionId = ((await createRes.json()) as { id: string }).id;
				server.signal.throwIfAborted();
			}

			const model = parseModel(config.selectedModel);
			const session: ServeSession = {
				server,
				serverUrl,
				eventStreamClosed: false,
				opcodeSessionId,
				sandboxPath: config.sandboxPath,
				done: false,
				crashed: false,
				events: [],
				notifyStream: null,
				returnGate: config.returnHook && { ...config.returnHook, fetchFn: this.fetchFn },
				gateForceCount: 0,
				answerTurn: 0,
				configSessionId: config.sessionId,
				modelTier: config.modelTier,
				sseAbort,
				assistantMessageIds: new Set(),
				latestPartText: new Map(),
				emittedToolPartIds: new Set(),
				parsedModel: model,
				...(config.holdOpen ? { holdOpen: config.holdOpen } : {}),
				held: false,
				reconnecting: false,
				dispatchingAnswer: false,
			};
			this.sessions.set(sessionId, session);

			// @lore: OpenCode events are live only — subscribe before the opening prompt can emit idle
			await this.subscribeSse(session);
			server.signal.throwIfAborted();
			if (session.crashed)
				throw new Error("OpenCode event stream closed before the opening prompt");

			const promptBody: Record<string, unknown> = {
				parts: [{ type: "text", text }],
			};
			// @lore: prompt_async model uses modelID (not id); session create uses id
			if (model) {
				promptBody.model = { providerID: model.providerID, modelID: model.id };
			}
			const promptRes = await this.fetchFn(
				`${serverUrl}/session/${opcodeSessionId}/prompt_async?${params}`,
				{
					method: "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify(promptBody),
					signal: sseAbort.signal,
				},
			);
			if (!promptRes.ok) {
				throw new Error(
					`opencode /session/${opcodeSessionId}/prompt_async failed: ${promptRes.status}`,
				);
			}

			server.signal.throwIfAborted();

			return { sessionId };
		} catch (error) {
			sseAbort.abort();
			this.sessions.delete(sessionId);
			this.releaseSession(server);
			throw error;
		}
	}

	async *streamEvents(handle: SessionHandle): AsyncGenerator<HarnessEvent> {
		const session = this.sessions.get(handle.sessionId);
		if (!session) return;

		let cursor = 0;

		while (true) {
			while (cursor < session.events.length) {
				const evt = session.events[cursor++];
				if (evt) yield evt;
			}

			if (session.done && (!session.dispatchingAnswer || session.crashed || session.stopPromise)) {
				if (session.crashed || session.stopPromise) break;
				if (!this.isWaiting(session) && session.returnGate && !session.sseAbort.signal.aborted) {
					const answerTurn = session.answerTurn;
					const forceMessage = await this.checkReturnGate(session);
					// A crash yields its error event first; a delivered answer reopened the turn.
					if (session.crashed || !session.done || answerTurn !== session.answerTurn) continue;
					if (forceMessage !== null && !session.stopPromise && !this.isWaiting(session)) {
						await this.sendFollowUpPrompt(session, forceMessage);
						continue;
					}
				}
				if (!session.stopPromise && this.isWaiting(session)) {
					if (!session.held) {
						if (session.eventStreamClosed || session.server.signal.aborted) {
							this.crashSession(session, "OpenCode lost its event stream before waiting");
							continue;
						}
						// OpenCode stores the conversation on disk. Keep the handle
						// while releasing the shared process until the answer arrives.
						session.held = true;
						session.sseAbort.abort();
						this.releaseSession(session.server);
					}
				} else {
					break;
				}
			}

			await new Promise<void>((resolve) => {
				session.notifyStream = () => {
					session.notifyStream = null;
					resolve();
				};
			});
		}
	}

	stopSession(handle: SessionHandle): Promise<SessionResult> {
		const session = this.sessions.get(handle.sessionId);
		if (!session) return Promise.resolve({ outcome: "crashed", tokenUsage: { byTier: {} } });

		session.stopPromise ??= this.stopAndFinishSession(handle.sessionId, session);
		return session.stopPromise;
	}

	private async stopAndFinishSession(
		sessionId: string,
		session: ServeSession,
	): Promise<SessionResult> {
		if (
			(!session.done || session.crashed) &&
			!session.held &&
			!session.reconnecting &&
			!session.server.signal.aborted
		) {
			const params = new URLSearchParams({ directory: session.sandboxPath });
			// @lore: await the abort — the server can be killed right after, and an un-awaited fetch then rejects unhandled
			try {
				await Promise.race([
					this.fetchFn(`${session.serverUrl}/session/${session.opcodeSessionId}/abort?${params}`, {
						method: "POST",
						signal: session.server.signal,
					}),
					new Promise<never>((_, reject) =>
						setTimeout(() => reject(new Error("abort timed out")), this.abortTimeoutMs).unref(),
					),
				]);
			} catch {
				// The abort can race with server shutdown.
			}
		}
		session.sseAbort.abort();
		this.markDone(session);
		return this.finishSession(sessionId, session);
	}

	async deliver(
		handle: SessionHandle,
		text: string,
		onDispatch?: () => void,
	): Promise<"delivered" | "unsupported"> {
		const session = this.sessions.get(handle.sessionId);
		if (!session || session.crashed || session.stopPromise || session.dispatchingAnswer) {
			return "unsupported";
		}
		const answering = this.isWaiting(session);
		if (session.done && !answering) return "unsupported";
		if (!session.held && session.server.signal.aborted) return "unsupported";

		const params = new URLSearchParams({ directory: session.sandboxPath });
		const body: Record<string, unknown> = { parts: [{ type: "text", text }] };
		// @lore: pass model on every prompt_async — a steer without model falls back to the user's OpenCode default, silently switching model mid-run
		if (session.parsedModel) {
			body.model = { providerID: session.parsedModel.providerID, modelID: session.parsedModel.id };
		}
		// The answer can arrive before the asking turn goes idle. Keep its
		// transport open until the server acknowledges the answer.
		if (answering) {
			session.dispatchingAnswer = true;
			session.answerTurn++;
		}
		let delivered = false;
		try {
			if (session.held) {
				const server = this.ensureServer();
				server.activeSessions++;
				session.server = server;
				session.sseAbort = new AbortController();
				session.eventStreamClosed = false;
				session.held = false;
				session.done = false;
				session.reconnecting = true;
				session.serverUrl = await server.ready;
				session.sseAbort.signal.throwIfAborted();
				await this.subscribeSse(session);
				session.reconnecting = false;
			}
			if (session.crashed || session.stopPromise) return "unsupported";
			session.sseAbort.signal.throwIfAborted();
			if (session.eventStreamClosed) throw new Error("OpenCode event stream is closed");
			if (answering) {
				session.done = false;
				session.gateForceCount = 0;
			}
			onDispatch?.();
			const res = await this.fetchFn(
				`${session.serverUrl}/session/${session.opcodeSessionId}/prompt_async?${params}`,
				{
					method: "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify(body),
					signal: session.sseAbort.signal,
				},
			);
			if (!res.ok) throw new Error(`HTTP ${res.status}`);
			delivered = !(session.sseAbort.signal.aborted || session.crashed || session.stopPromise);
		} catch (error) {
			if (answering && !session.stopPromise) {
				this.crashSession(session, `OpenCode answer prompt failed: ${String(error)}`);
			}
		} finally {
			if (answering) {
				session.reconnecting = false;
				session.dispatchingAnswer = false;
			}
			session.notifyStream?.();
		}
		return delivered ? "delivered" : "unsupported";
	}

	getCapabilities(): HarnessCapabilities {
		return {
			preCompactionTrigger: false,
			subAgents: false,
			modelProviders: [],
			mcpSupport: true,
			// @lore: sdk-inprocess channel — gate runs entirely in streamEvents(); no file hook written to sandbox; no opencode plugin needed
			returnEnforcement: "sdk-inprocess",
			// @lore: opencode-json — MCP server written to opencode.json in sandbox cwd; token is inline in headers.Authorization
			cliMcpDialect: "opencode-json",
		};
	}

	/**
	 * Count of enforcement-gate forced follow-up turns for the given config session id.
	 * Returns 0 when no gate was configured or the session is unknown.
	 */
	getForceReturnCount(sessionId: string): number {
		for (const session of this.sessions.values()) {
			if (session.configSessionId === sessionId) {
				return session.gateForceCount;
			}
		}
		return this.forceReturnCounts.get(sessionId) ?? 0;
	}

	// ── Private helpers ────────────────────────────────────────────────────────

	private ensureServer(): ServeServer {
		if (this.server) return this.server;

		const child = this.spawnFn("opencode", ["serve", "--port", "0"], {
			env: this.buildServerEnv(),
			stdio: ["ignore", "pipe", "pipe"],
			detached: false,
		});
		let resolveReady!: (url: string) => void;
		let rejectReady!: (error: Error) => void;
		const ready = new Promise<string>((resolve, reject) => {
			resolveReady = resolve;
			rejectReady = reject;
		});
		const controller = new AbortController();
		let stdoutBuf = "";
		const onStdout = (chunk: Buffer): void => {
			stdoutBuf += chunk.toString();
			// @lore: OpenCode announces the ephemeral port on stdout
			const url = /listening on (http:\/\/127\.0\.0\.1:\d+)/.exec(stdoutBuf)?.[1];
			if (url) {
				child.stdout?.off("data", onStdout);
				clearTimeout(timeout);
				resolveReady(url);
			}
		};
		const server: ServeServer = {
			child,
			ready,
			signal: controller.signal,
			activeSessions: 0,
			close: (error) => {
				child.stdout?.off("data", onStdout);
				clearTimeout(timeout);
				rejectReady(error);
				controller.abort(error);
			},
		};
		const timeout = setTimeout(
			() => this.killServer(new Error("OpenCode server timed out waiting for port")),
			10_000,
		);
		this.server = server;
		child.stdout?.on("data", onStdout);
		child.on("error", (error) => this.closeServer(server, error));
		child.once("exit", () => this.closeServer(server, new Error("OpenCode server exited")));
		return server;
	}

	private closeServer(server: ServeServer, error: Error): void {
		// @lore: late child exit can arrive after a replacement starts — close only the owning server
		if (this.server !== server) return;
		this.server = undefined;
		server.close(error);
		for (const session of this.sessions.values()) {
			if (session.server !== server || session.held) continue;
			if (!session.stopPromise && (!session.done || this.isWaiting(session))) {
				this.crashSession(session, error.message);
			}
			session.sseAbort.abort();
		}
	}

	private buildServerEnv(): Record<string, string> {
		// @lore: XDG_DATA_HOME passed through so opencode finds the user's auth.json at its real path
		const allowlist = ["PATH", "HOME", "LANG", "OPENROUTER_API_KEY", "XDG_DATA_HOME"];
		const env: Record<string, string> = {};
		for (const key of allowlist) {
			const val = process.env[key];
			if (val !== undefined) env[key] = val;
		}
		// Isolated config dir: prevents user's global ~/.config/opencode plugins from loading.
		env.XDG_CONFIG_HOME = this.xdgConfigHome;
		// @lore: OPENCODE_PERMISSION — without it opencode asks before each tool call; non-TTY auto-rejects; {"*":"allow"} grants headless approval
		env.OPENCODE_PERMISSION = '{"*":"allow"}';
		return env;
	}

	private async subscribeSse(session: ServeSession): Promise<void> {
		const params = new URLSearchParams({ directory: session.sandboxPath });
		const res = await this.fetchFn(`${session.serverUrl}/event?${params}`, {
			signal: session.sseAbort.signal,
		});
		if (!(res.ok && res.body)) {
			throw new Error(`OpenCode event stream unavailable (HTTP ${res.status})`);
		}
		void this.readSse(session, session.sseAbort.signal, res.body.getReader());
	}

	private async readSse(
		session: ServeSession,
		signal: AbortSignal,
		reader: ReadableStreamDefaultReader<Uint8Array>,
	): Promise<void> {
		const decoder = new TextDecoder();
		let buf = "";
		try {
			while (!signal.aborted) {
				const { done, value } = await reader.read();
				if (done || signal.aborted) break;

				buf += decoder.decode(value, { stream: true });
				const lines = buf.split("\n");
				buf = lines.pop() ?? "";

				for (const line of lines) {
					if (!line.startsWith("data: ")) continue;
					try {
						const raw = JSON.parse(line.slice(6)) as {
							type: string;
							properties?: unknown;
						};
						this.handleSseEvent(session, raw);
					} catch {
						// Skip unparseable lines.
					}
				}
			}
		} catch {
			// Read failures have the same effect as a closed stream.
		} finally {
			reader.releaseLock();
			if (!signal.aborted) {
				session.eventStreamClosed = true;
				if (!session.stopPromise && (!session.done || this.isWaiting(session))) {
					this.crashSession(session, "OpenCode event stream closed before idle");
				}
			}
		}
	}

	private handleSseEvent(session: ServeSession, raw: { type: string; properties?: unknown }): void {
		const props = (raw.properties ?? {}) as Record<string, unknown>;

		// Filter: skip events from other sessions (global SSE carries all sessions).
		if (props.sessionID !== undefined && props.sessionID !== session.opcodeSessionId) return;

		switch (raw.type) {
			case "session.idle":
				// @lore: session.idle is the authoritative done signal in the stable opencode API
				if (!session.reconnecting) this.markDone(session);
				break;
			case "session.error": {
				// Model/API failure (auth, context overflow, etc.) — session cannot continue.
				const errorObj = props.error as Record<string, unknown> | undefined;
				const errorData = errorObj?.data as Record<string, unknown> | undefined;
				const errorName =
					typeof errorObj?.name === "string" ? errorObj.name : "OpenCodeSessionError";
				const errorMsg = typeof errorData?.message === "string" ? errorData.message : errorName;
				this.crashSession(session, errorMsg, errorName);
				break;
			}
			case "message.updated": {
				const info = props.info as Record<string, unknown> | undefined;
				if (info?.role === "assistant" && typeof info.id === "string") {
					session.assistantMessageIds.add(info.id);
				}
				break;
			}
			case "message.part.updated": {
				const part = props.part as Record<string, unknown> | undefined;
				if (!part) break;
				const event = parsePartEvent(session, part);
				if (event) {
					session.events.push(event);
					session.notifyStream?.();
				}
				break;
			}
			default:
				// All other event types ignored.
				break;
		}
	}

	/** The run asked and waits on the answer, so an idle session is still live. */
	private isWaiting(session: ServeSession): boolean {
		return session.held || (session.holdOpen?.() ?? false);
	}

	private markDone(session: ServeSession): void {
		session.done = true;
		session.notifyStream?.();
	}

	private crashSession(
		session: ServeSession,
		message: string,
		code = "OpenCodeTransportError",
	): void {
		if (session.crashed) return;
		session.crashed = true;
		// @lore: run orchestration reads crash events from the stream and metrics from stopSession
		session.events.push({ type: "error", message, code });
		this.markDone(session);
	}

	private async sendFollowUpPrompt(session: ServeSession, forceMessage: string): Promise<void> {
		if (session.eventStreamClosed || session.server.signal.aborted) {
			this.crashSession(session, "OpenCode return check needs a live event stream");
			return;
		}

		session.done = false;
		const params = new URLSearchParams({ directory: session.sandboxPath });
		const body: Record<string, unknown> = { parts: [{ type: "text", text: forceMessage }] };
		if (session.parsedModel) {
			body.model = { providerID: session.parsedModel.providerID, modelID: session.parsedModel.id };
		}
		try {
			const res = await this.fetchFn(
				`${session.serverUrl}/session/${session.opcodeSessionId}/prompt_async?${params}`,
				{
					method: "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify(body),
					signal: session.sseAbort.signal,
				},
			);
			if (!res.ok) throw new Error(`HTTP ${res.status}`);
		} catch (error) {
			if (!session.stopPromise) {
				this.crashSession(session, `OpenCode follow-up prompt failed: ${String(error)}`);
			}
		}
	}

	private async checkReturnGate(session: ServeSession): Promise<string | null> {
		const gate = session.returnGate;
		if (!gate) return null;
		// Exhaust budget → approve; avoids infinite forced loops.
		if (session.gateForceCount >= gate.forceBudget) return null;

		const answerTurn = session.answerTurn;
		try {
			const response = await gate.fetchFn(`${gate.mcpUrl}/return-status`, {
				method: "POST",
				headers: {
					Authorization: `Bearer ${gate.bridgeToken}`,
					"Content-Type": "application/json",
				},
				body: "{}",
				signal: session.sseAbort.signal,
			});
			const text = (await response.text()).trim();
			if (text && answerTurn === session.answerTurn && !session.crashed && !session.stopPromise) {
				session.gateForceCount++;
				this.forceReturnCounts.set(session.configSessionId, session.gateForceCount);
				return text;
			}
		} catch {
			if (
				answerTurn === session.answerTurn &&
				session.server.signal.aborted &&
				!session.stopPromise
			) {
				this.crashSession(session, "OpenCode server stopped during the return check");
			}
			// Bridge unreachable — approve (drain-gate floor backstops)
		}
		return null;
	}

	private finishSession(sessionId: string, session: ServeSession): SessionResult {
		this.forceReturnCounts.set(session.configSessionId, session.gateForceCount);
		this.sessions.delete(sessionId);
		if (!session.held) this.releaseSession(session.server);
		return { outcome: session.crashed ? "crashed" : "completed", tokenUsage: { byTier: {} } };
	}

	private releaseSession(server: ServeServer): void {
		server.activeSessions--;
		if (server === this.server && server.activeSessions === 0) this.killServer();
	}

	killServer(error = new Error("OpenCode server was stopped")): void {
		const server = this.server;
		if (!server) return;
		this.closeServer(server, error);
		if (server.child.pid !== undefined) {
			try {
				// @lore: OpenCode's Bun process traps SIGTERM — SIGKILL ensures it exits
				this.killFn(server.child.pid, "SIGKILL");
			} catch {
				// Already exited.
			}
		}
	}
}
