/**
 * Unit tests for OpenCodeServeAdapter.
 * All process and network calls are injected fakes — no binary or server needed.
 */

import type { ChildProcess, spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { OpenCodeServeAdapter } from "../opencode-serve-adapter.js";

// ── Helpers ───────────────────────────────────────────────────────────────────

function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
	let resolve!: (value: T) => void;
	const promise = new Promise<T>((complete) => {
		resolve = complete;
	});
	return { promise, resolve };
}

/** A fake SSE stream that lets tests push events and close the stream. */
class FakeSseStream {
	private readonly chunks: string[] = [];
	// Tracked so pull() can close immediately if close() was called before the first read.
	private closed = false;
	private readonly readers: Array<{
		resolve(result: { done: boolean; value?: Uint8Array }): void;
	}> = [];

	/** Push an event in the stable API format: {type, properties}. */
	pushEvent(type: string, properties: Record<string, unknown>): void {
		if (this.closed) return;
		const event = { type, properties };
		const line = `data: ${JSON.stringify(event)}\n\n`;
		const chunk = new TextEncoder().encode(line);
		if (this.readers.length > 0) {
			const r = this.readers.shift();
			r?.resolve({ done: false, value: chunk });
		} else {
			this.chunks.push(line);
		}
	}

	close(): void {
		this.closed = true;
		if (this.readers.length > 0) {
			for (const r of this.readers) {
				r.resolve({ done: true });
			}
			this.readers.length = 0;
		}
	}

	asReadableStream(): ReadableStream<Uint8Array> {
		const pushChunks = this.chunks;
		const readers = this.readers;
		const isClosed = () => this.closed;
		return new ReadableStream<Uint8Array>({
			pull(controller) {
				if (pushChunks.length > 0) {
					const line = pushChunks.shift();
					if (line) controller.enqueue(new TextEncoder().encode(line));
					return;
				}
				if (isClosed()) {
					controller.close();
					return;
				}
				return new Promise<void>((resolve) => {
					readers.push({
						resolve(result: { done: boolean; value?: Uint8Array }) {
							if (result.done) {
								controller.close();
							} else if (result.value) {
								controller.enqueue(result.value);
							}
							resolve();
						},
					});
				});
			},
		});
	}
}

/** Build a minimal SessionConfig for tests. */
function makeConfig(overrides?: {
	sessionId?: string;
	sandboxPath?: string;
	instruction?: string;
	selectedModel?: string;
	returnHook?: { bridgeToken: string; mcpUrl: string; forceBudget: number };
}) {
	return {
		sessionId: overrides?.sessionId ?? "test-session-1",
		sandboxPath: overrides?.sandboxPath ?? "/tmp/sandbox",
		assembledPrompt: "test prompt",
		instruction: overrides?.instruction ?? "say HELLO",
		modelTier: "workhorse" as const,
		tools: [],
		selectedModel: overrides?.selectedModel,
		mcpConnectionInfo: undefined,
		returnHook: overrides?.returnHook,
	};
}

/** Build a fake spawn that immediately emits the port line on stdout (mirrors real opencode behavior). */
function makeFakeSpawn(port = 19800): typeof spawn {
	return vi.fn(() => {
		const stdout = new EventEmitter() as unknown as NonNullable<ChildProcess["stdout"]>;
		const child = Object.assign(new EventEmitter() as unknown as ChildProcess, {
			stdin: null,
			stdout,
			stderr: null,
			pid: 99999,
		});
		setImmediate(() => {
			stdout.emit("data", Buffer.from(`opencode server listening on http://127.0.0.1:${port}\n`));
		});
		return child;
	}) as unknown as typeof spawn;
}

/** Build a fake fetch that intercepts opencode stable API calls. */
function makeFakeFetch(sseStream: FakeSseStream) {
	return vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
		const urlStr = String(url);

		// Session create: POST /session?directory=...
		if (urlStr.includes("/session?") && !urlStr.includes("/session/") && init?.method === "POST") {
			return new Response(JSON.stringify({ id: "ses_fake123" }), {
				status: 200,
				headers: { "Content-Type": "application/json" },
			});
		}

		// Prompt async: POST /session/ses_fake123/prompt_async
		if (urlStr.includes("/session/ses_fake123/prompt_async") && init?.method === "POST") {
			return new Response(null, { status: 204 });
		}

		// Global SSE event stream: GET /event
		if (urlStr.includes("/event?")) {
			return new Response(sseStream.asReadableStream(), {
				status: 200,
				headers: { "Content-Type": "text/event-stream" },
			});
		}

		// Abort: POST /session/ses_fake123/abort
		if (urlStr.includes("/abort") && init?.method === "POST") {
			return new Response(JSON.stringify(true), { status: 200 });
		}

		return new Response("not found", { status: 404 });
	});
}

// ── Tests ─────────────────────────────────────────────────────────────────────

describe("OpenCodeServeAdapter", () => {
	let xdgCfgDir: string;

	beforeEach(() => {
		xdgCfgDir = fs.mkdtempSync(path.join(os.tmpdir(), "oc-test-cfg-"));
	});

	afterEach(() => {
		fs.rmSync(xdgCfgDir, { recursive: true, force: true });
		vi.restoreAllMocks();
	});

	test("startSession creates session and sends initial prompt", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig({ instruction: "say HELLO" }));
		expect(handle.sessionId).toMatch(/^opencode-serve-/);

		// Session create was called with directory query param (not in body)
		const createCall = fakeFetch.mock.calls.find(
			([url]) => String(url).includes("/session?") && !String(url).includes("/session/"),
		);
		expect(createCall).toBeDefined();
		expect(String(createCall?.[0])).toContain("directory=");

		// Initial prompt was sent via prompt_async
		const promptCall = fakeFetch.mock.calls.find(([url]) => String(url).includes("/prompt_async"));
		expect(promptCall).toBeDefined();
		const promptBody = JSON.parse(promptCall?.[1]?.body as string) as {
			parts: Array<{ type: string; text: string }>;
		};
		expect(promptBody.parts[0]?.text).toBe("say HELLO");

		sseStream.close();
	});

	test("streamEvents yields text events from SSE stream", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		setImmediate(() => {
			// Announce assistant message first so text parts are emitted.
			sseStream.pushEvent("message.updated", {
				sessionID: "ses_fake123",
				info: { id: "msg1", role: "assistant" },
			});
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: { id: "prt1", messageID: "msg1", type: "text", text: "Hello" },
			});
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: { id: "prt2", messageID: "msg1", type: "text", text: " World" },
			});
			sseStream.close();
		});

		const events: Array<{ type: string; text?: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		const completions = events.filter(
			(e) => e.type === "completion" && (e as { text: string }).text !== "",
		);
		expect(completions.map((e) => (e as { text: string }).text)).toEqual(["Hello", " World"]);
	});

	test("text from user messages is not emitted", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		setImmediate(() => {
			// User message — no message.updated with role "assistant"
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: { id: "prt_user", messageID: "msg_user", type: "text", text: "user prompt" },
			});
			// Only then announce the assistant message
			sseStream.pushEvent("message.updated", {
				sessionID: "ses_fake123",
				info: { id: "msg_asst", role: "assistant" },
			});
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: { id: "prt_asst", messageID: "msg_asst", type: "text", text: "assistant reply" },
			});
			sseStream.close();
		});

		const events: Array<{ type: string; text?: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		const completions = events
			.filter((e) => e.type === "completion")
			.map((e) => (e as { text: string }).text);
		// Only assistant reply, not user prompt
		expect(completions).toEqual(["assistant reply"]);
	});

	test("streamEvents yields tool_call events", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		setImmediate(() => {
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: {
					id: "prt_tool1",
					messageID: "msg1",
					type: "tool",
					callID: "call1",
					tool: "bash",
					state: { status: "running", input: { command: "echo hi" }, time: { start: 1 } },
				},
			});
			sseStream.close();
		});

		const events: Array<{ type: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		const toolCall = events.find((e) => e.type === "tool_call") as
			| { type: string; toolName: string; args: Record<string, unknown> }
			| undefined;
		expect(toolCall?.toolName).toBe("bash");
		expect(toolCall?.args).toEqual({ command: "echo hi" });
	});

	test("tool_call emitted only once per part (deduplicated across state updates)", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		setImmediate(() => {
			// Same part ID emitted twice (pending → running state update)
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: {
					id: "prt_tool1",
					messageID: "msg1",
					type: "tool",
					callID: "call1",
					tool: "bash",
					state: { status: "pending", input: { command: "echo hi" }, raw: "" },
				},
			});
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: {
					id: "prt_tool1",
					messageID: "msg1",
					type: "tool",
					callID: "call1",
					tool: "bash",
					state: { status: "running", input: { command: "echo hi" }, time: { start: 1 } },
				},
			});
			sseStream.close();
		});

		const events: Array<{ type: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		const toolCalls = events.filter((e) => e.type === "tool_call");
		expect(toolCalls).toHaveLength(1);
	});

	test("session.idle event marks session done", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		setImmediate(() => {
			sseStream.pushEvent("message.updated", {
				sessionID: "ses_fake123",
				info: { id: "msg1", role: "assistant" },
			});
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_fake123",
				part: { id: "prt1", messageID: "msg1", type: "text", text: "done" },
			});
			// session.idle ends the session without closing the SSE stream
			sseStream.pushEvent("session.idle", { sessionID: "ses_fake123" });
		});

		const events: Array<{ type: string; text?: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		const completions = events.filter((e) => e.type === "completion");
		expect(completions).toHaveLength(1);

		// Clean up
		sseStream.close();
	});

	test("a long quiet run stays open until session.idle", async () => {
		vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
		try {
			const sseStream = new FakeSseStream();
			const adapter = new OpenCodeServeAdapter({
				spawnFn: makeFakeSpawn(),
				fetchFn: makeFakeFetch(sseStream) as typeof globalThis.fetch,
				xdgConfigHome: xdgCfgDir,
			});
			const handle = await adapter.startSession(makeConfig());

			// Ten minutes of a silent shell command: no events, the run is still going.
			await vi.advanceTimersByTimeAsync(10 * 60_000);
			expect(await adapter.deliver(handle, "still there?")).toBe("delivered");

			setImmediate(() => sseStream.pushEvent("session.idle", { sessionID: "ses_fake123" }));
			for await (const _ of adapter.streamEvents(handle)) {
				// drain until session.idle ends the run
			}
			expect(await adapter.deliver(handle, "after idle")).toBe("unsupported");
			sseStream.close();
		} finally {
			vi.useRealTimers();
		}
	});

	test("session.error event → crashed outcome and error event emitted", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		setImmediate(() => {
			sseStream.pushEvent("session.error", {
				sessionID: "ses_fake123",
				error: {
					name: "ProviderAuthError",
					data: { providerID: "openrouter", message: "invalid api key" },
				},
			});
		});

		const events: Array<{ type: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		const result = await adapter.stopSession(handle);
		expect(result.outcome).toBe("crashed");

		const errorEvents = events.filter((e) => e.type === "error") as Array<{
			type: string;
			message: string;
			code: string;
		}>;
		expect(errorEvents).toHaveLength(1);
		expect(errorEvents[0]?.message).toBe("invalid api key");
		expect(errorEvents[0]?.code).toBe("ProviderAuthError");

		sseStream.close();
	});

	test("events from other sessions are ignored", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		setImmediate(() => {
			// Event from a DIFFERENT session — must be ignored
			sseStream.pushEvent("message.updated", {
				sessionID: "ses_other999",
				info: { id: "msg_other", role: "assistant" },
			});
			sseStream.pushEvent("message.part.updated", {
				sessionID: "ses_other999",
				part: { id: "prt_other", messageID: "msg_other", type: "text", text: "not ours" },
			});
			sseStream.pushEvent("session.idle", { sessionID: "ses_other999" });
			// Correct session idle
			sseStream.pushEvent("session.idle", { sessionID: "ses_fake123" });
		});

		const events: Array<{ type: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		const completions = events.filter((e) => e.type === "completion");
		expect(completions).toHaveLength(0);
		// Clean up
		sseStream.close();
	});

	test("deliver sends prompt_async with text and model", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(
			makeConfig({ selectedModel: "openrouter/mistral/mistral-7b" }),
		);
		const result = await adapter.deliver(handle, "focus on the main task");
		expect(result).toBe("delivered");

		// The deliver call must include both the text and the model
		const steerCall = fakeFetch.mock.calls
			.filter(([url]) => String(url).includes("/prompt_async"))
			.pop();
		const steerBody = JSON.parse(steerCall?.[1]?.body as string) as {
			parts: Array<{ type: string; text: string }>;
			model?: { providerID: string; modelID: string };
		};
		expect(steerBody.parts[0]?.text).toBe("focus on the main task");
		expect(steerBody.model).toEqual({ providerID: "openrouter", modelID: "mistral/mistral-7b" });

		sseStream.close();
	});

	test("deliver returns unsupported after session is done", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());
		sseStream.close();

		// Wait for session to finish
		for await (const _ of adapter.streamEvents(handle)) {
			// drain
		}

		const result = await adapter.deliver(handle, "too late");
		expect(result).toBe("unsupported");
	});

	test("getCapabilities returns sdk-inprocess and opencode-json", () => {
		const adapter = new OpenCodeServeAdapter({ xdgConfigHome: xdgCfgDir });
		const caps = adapter.getCapabilities();
		expect(caps.returnEnforcement).toBe("sdk-inprocess");
		expect(caps.cliMcpDialect).toBe("opencode-json");
		expect(caps.mcpSupport).toBe(true);
	});

	test("concurrent stopSession calls send one abort and return the same outcome", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());
		const results = await Promise.all([adapter.stopSession(handle), adapter.stopSession(handle)]);
		expect(results.map((result) => result.outcome)).toEqual(["completed", "completed"]);
		expect(fakeFetch.mock.calls.filter(([url]) => String(url).includes("/abort?"))).toHaveLength(1);
	});

	test("stopSession abort failure does not produce an unhandled rejection", async () => {
		// Plain function (not vi.fn) — vi.fn attaches an internal .catch to track mock calls, which
		// prevents the unhandledRejection event from firing and makes this test unable to go red.
		const plainFetch = async (url: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
			const urlStr = String(url);
			if (
				urlStr.includes("/session?") &&
				!urlStr.includes("/session/") &&
				init?.method === "POST"
			) {
				return new Response(JSON.stringify({ id: "ses_abort_fail" }), { status: 200 });
			}
			if (urlStr.includes("/prompt_async") && init?.method === "POST") {
				return new Response(null, { status: 204 });
			}
			if (urlStr.includes("/event?")) {
				return new Response(new ReadableStream());
			}
			if (urlStr.includes("/abort") && init?.method === "POST") {
				// Reject — server died just before the abort arrived
				throw new TypeError("fetch failed");
			}
			return new Response("ok", { status: 200 });
		};

		const unhandledRejections: unknown[] = [];
		const urHandler = (reason: unknown) => {
			unhandledRejections.push(reason);
		};
		process.on("unhandledRejection", urHandler);

		try {
			const fakeSpawn = makeFakeSpawn();
			const adapter = new OpenCodeServeAdapter({
				spawnFn: fakeSpawn,
				fetchFn: plainFetch as typeof globalThis.fetch,
				xdgConfigHome: xdgCfgDir,
				// Short timeout so the test does not wait for the 2s default
				abortTimeoutMs: 100,
			});

			const handle = await adapter.startSession(makeConfig());
			// Session is not done — stopSession must hit the abort path
			const result = await adapter.stopSession(handle);
			expect(result.outcome).toBe("completed");
			// Give Node.js a tick to detect any unhandled rejection from the abort fetch
			await new Promise<void>((resolve) => setImmediate(resolve));
			expect(unhandledRejections, "stopSession must not leave an unhandled rejection").toHaveLength(
				0,
			);
		} finally {
			process.off("unhandledRejection", urHandler);
		}
	});

	test("model passed to prompt_async as {providerID, modelID}", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const fakeSpawn = makeFakeSpawn();

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		await adapter.startSession(makeConfig({ selectedModel: "openrouter/z-ai/glm-4.7-flash" }));

		// Model appears on prompt_async (not on session create)
		const promptCall = fakeFetch.mock.calls.find(([url]) => String(url).includes("/prompt_async"));
		const promptBody = JSON.parse(promptCall?.[1]?.body as string) as {
			model?: { providerID: string; modelID: string };
		};
		expect(promptBody.model).toEqual({
			providerID: "openrouter",
			modelID: "z-ai/glm-4.7-flash",
		});

		sseStream.close();
	});

	test("return gate blocks and sends follow-up prompt", async () => {
		const sseStream = new FakeSseStream();

		let fetchCallCount = 0;
		let promptCount = 0;
		const fetchFn = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
			const urlStr = String(url);

			if (
				urlStr.includes("/session?") &&
				!urlStr.includes("/session/") &&
				init?.method === "POST"
			) {
				return new Response(JSON.stringify({ id: "ses_gate" }), { status: 200 });
			}
			if (urlStr.includes("/session/ses_gate/prompt_async") && init?.method === "POST") {
				promptCount++;
				if (promptCount > 1) {
					// Follow-up prompt (gate re-engage) — schedule idle so the generator exits
					setImmediate(() => {
						sseStream.pushEvent("session.idle", { sessionID: "ses_gate" });
					});
				}
				return new Response(null, { status: 204 });
			}
			if (urlStr.includes("/event?")) {
				return new Response(sseStream.asReadableStream(), {
					status: 200,
					headers: { "Content-Type": "text/event-stream" },
				});
			}
			if (urlStr.includes("/return-status")) {
				fetchCallCount++;
				// Block on first call, approve on second
				const text = fetchCallCount === 1 ? "Please return to the topic." : "";
				return new Response(text, { status: 200 });
			}
			return new Response("ok", { status: 200 });
		});

		const fakeSpawn = makeFakeSpawn();
		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fetchFn as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(
			makeConfig({
				returnHook: {
					bridgeToken: "test-token",
					mcpUrl: "http://localhost:9/api/mcp/x",
					forceBudget: 5,
				},
			}),
		);

		// Signal first turn done via session.idle (stream stays open for follow-up turn)
		setImmediate(() => {
			sseStream.pushEvent("session.idle", { sessionID: "ses_gate" });
		});

		// Drain the stream — gate fires, follow-up sent, then approved
		const events: Array<{ type: string }> = [];
		for await (const evt of adapter.streamEvents(handle)) {
			events.push(evt);
		}

		// Return gate was checked at least twice (once blocked, once approved)
		expect(fetchCallCount).toBeGreaterThanOrEqual(2);
		// Force return count was incremented
		expect(adapter.getForceReturnCount("test-session-1")).toBeGreaterThanOrEqual(1);
	});

	test("spawn receives isolated XDG env — no full-env leak", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);

		let capturedEnv: Record<string, string> | undefined;
		const fakeSpawn = vi.fn(
			(_cmd: string, _args: string[], opts: { env?: Record<string, string> }) => {
				capturedEnv = opts.env;
				const stdout = new EventEmitter() as unknown as NonNullable<ChildProcess["stdout"]>;
				const child = Object.assign(new EventEmitter() as unknown as ChildProcess, {
					stdin: null,
					stdout,
					stderr: null,
					pid: 99998,
				});
				setImmediate(() => {
					stdout.emit("data", Buffer.from("opencode server listening on http://127.0.0.1:19900\n"));
				});
				return child;
			},
		);

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn as unknown as typeof spawn,
			fetchFn: fakeFetch as typeof globalThis.fetch,
			xdgConfigHome: xdgCfgDir,
		});

		await adapter.startSession(makeConfig());

		// XDG_CONFIG_HOME must be the isolated dir; XDG_DATA_HOME is passed through from process.env
		expect(capturedEnv?.XDG_CONFIG_HOME).toBe(xdgCfgDir);
		expect(capturedEnv?.OPENCODE_PERMISSION).toBe('{"*":"allow"}');

		// Env must not contain random process env keys (no full-env passthrough)
		const allowlist = [
			"PATH",
			"HOME",
			"LANG",
			"OPENROUTER_API_KEY",
			"XDG_DATA_HOME",
			"XDG_CONFIG_HOME",
			"OPENCODE_PERMISSION",
		];
		const leakedKeys = Object.keys(process.env).filter(
			(k) => !allowlist.includes(k) && capturedEnv?.[k] !== undefined,
		);
		expect(leakedKeys, "env must not leak process.env keys outside the allowlist").toHaveLength(0);

		sseStream.close();
	});

	test("server exits mid-turn → session ends as crashed", async () => {
		let serverChild: EventEmitter | undefined;
		const fakeSpawn = vi.fn(() => {
			const stdout = new EventEmitter() as unknown as NonNullable<ChildProcess["stdout"]>;
			const child = Object.assign(new EventEmitter() as unknown as ChildProcess, {
				stdin: null,
				stdout,
				stderr: null,
				pid: 99999,
			});
			serverChild = child as unknown as EventEmitter;
			setImmediate(() => {
				stdout.emit("data", Buffer.from("opencode server listening on http://127.0.0.1:19802\n"));
			});
			return child;
		}) as unknown as typeof spawn;

		const sse = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sse);

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			fetchFn: fakeFetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());

		serverChild?.emit("exit", 1, null);

		const events = [];
		for await (const event of adapter.streamEvents(handle)) events.push(event);
		expect(events).toEqual([
			expect.objectContaining({ type: "error", message: "OpenCode server exited" }),
		]);
		expect((await adapter.stopSession(handle)).outcome).toBe("crashed");
		sse.close();
	});

	test("session ending while second session start is in flight does not kill server", async () => {
		const killSpy = vi.fn();
		const sseStream1 = new FakeSseStream();
		const sseStream2 = new FakeSseStream();
		let sessionIdx = 0;
		let eventCallCount = 0;

		let releaseSession2Create: (() => void) | undefined;
		const session2CreateGate = new Promise<void>((resolve) => {
			releaseSession2Create = resolve;
		});

		const fakeFetch = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
			const urlStr = String(url);
			if (
				urlStr.includes("/session?") &&
				!urlStr.includes("/session/") &&
				init?.method === "POST"
			) {
				sessionIdx++;
				if (sessionIdx === 2) await session2CreateGate;
				return new Response(JSON.stringify({ id: `ses_s${sessionIdx}` }), { status: 200 });
			}
			if (urlStr.includes("/prompt_async") && init?.method === "POST") {
				return new Response(null, { status: 204 });
			}
			if (urlStr.includes("/event?")) {
				eventCallCount++;
				const stream = eventCallCount === 1 ? sseStream1 : sseStream2;
				return new Response(stream.asReadableStream(), {
					status: 200,
					headers: { "Content-Type": "text/event-stream" },
				});
			}
			return new Response("ok", { status: 200 });
		}) as typeof globalThis.fetch;

		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(19808),
			killFn: killSpy,
			fetchFn: fakeFetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle1 = await adapter.startSession(makeConfig({ sessionId: "s1" }));

		// Start session 2 without awaiting — it blocks at the create fetch.
		const session2Promise = adapter.startSession(makeConfig({ sessionId: "s2" }));

		// Let session 2 reach the blocked create call.
		await new Promise<void>((resolve) => setImmediate(resolve));

		// End session 1 while session 2's start is still in flight.
		sseStream1.pushEvent("session.idle", { sessionID: "ses_s1" });
		for await (const _ of adapter.streamEvents(handle1)) {
		}
		await adapter.stopSession(handle1);

		expect(
			killSpy,
			"server must stay alive while session 2 start is in flight",
		).not.toHaveBeenCalled();

		// Release session 2 and let it complete.
		releaseSession2Create?.();
		const handle2 = await session2Promise;

		setImmediate(() => sseStream2.pushEvent("session.idle", { sessionID: "ses_s2" }));
		for await (const _ of adapter.streamEvents(handle2)) {
		}
		const result = await adapter.stopSession(handle2);
		expect(result.outcome).toBe("completed");
		expect(killSpy, "server must be killed after last session ends").toHaveBeenCalledWith(
			99999,
			"SIGKILL",
		);
	});

	test("old server child exit after new server started does not crash new session", async () => {
		const killSpy = vi.fn();
		let spawnCallCount = 0;
		const pids = [11111, 22222];
		const spawnedChildren: EventEmitter[] = [];
		const sseStream1 = new FakeSseStream();
		const sseStream2 = new FakeSseStream();
		let sessionIdx = 0;
		let eventCallCount = 0;

		const fakeSpawn = vi.fn(() => {
			const idx = spawnCallCount++;
			const pid = pids[idx] ?? 33333;
			const port = 19809 + idx;
			const stdout = new EventEmitter() as unknown as NonNullable<ChildProcess["stdout"]>;
			const child = Object.assign(new EventEmitter() as unknown as ChildProcess, {
				stdin: null,
				stdout,
				stderr: null,
				pid,
			});
			spawnedChildren.push(child as unknown as EventEmitter);
			setImmediate(() => {
				stdout.emit("data", Buffer.from(`opencode server listening on http://127.0.0.1:${port}\n`));
			});
			return child;
		}) as unknown as typeof spawn;

		const fakeFetch = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
			const urlStr = String(url);
			if (
				urlStr.includes("/session?") &&
				!urlStr.includes("/session/") &&
				init?.method === "POST"
			) {
				sessionIdx++;
				return new Response(JSON.stringify({ id: `ses_s${sessionIdx}` }), { status: 200 });
			}
			if (urlStr.includes("/prompt_async") && init?.method === "POST") {
				return new Response(null, { status: 204 });
			}
			if (urlStr.includes("/event?")) {
				eventCallCount++;
				const stream = eventCallCount === 1 ? sseStream1 : sseStream2;
				return new Response(stream.asReadableStream(), {
					status: 200,
					headers: { "Content-Type": "text/event-stream" },
				});
			}
			return new Response("ok", { status: 200 });
		}) as typeof globalThis.fetch;

		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			killFn: killSpy,
			fetchFn: fakeFetch,
			xdgConfigHome: xdgCfgDir,
		});

		// Session 1: start, run, end — this kills server 1.
		const handle1 = await adapter.startSession(makeConfig({ sessionId: "s1" }));
		sseStream1.pushEvent("session.idle", { sessionID: "ses_s1" });
		for await (const _ of adapter.streamEvents(handle1)) {
		}
		await adapter.stopSession(handle1);
		expect(killSpy).toHaveBeenCalledWith(pids[0], "SIGKILL");

		// Session 2: starts on a fresh server 2.
		const handle2 = await adapter.startSession(makeConfig({ sessionId: "s2" }));
		expect(spawnCallCount).toBe(2);

		// Let the SSE subscription start.
		await new Promise<void>((resolve) => setImmediate(resolve));

		// Old child fires exit (delayed — common after SIGKILL on some platforms).
		spawnedChildren[0]?.emit("exit", null, "SIGKILL");

		// Session 2 must still be alive — deliver goes through the new server.
		const deliverResult = await adapter.deliver(handle2, "still alive?");
		expect(deliverResult, "session 2 must still be alive after old child exit").toBe("delivered");

		// Session 2 completes normally.
		setImmediate(() => sseStream2.pushEvent("session.idle", { sessionID: "ses_s2" }));
		for await (const _ of adapter.streamEvents(handle2)) {
		}
		const result2 = await adapter.stopSession(handle2);
		expect(result2.outcome).toBe("completed");
		expect(killSpy).toHaveBeenLastCalledWith(pids[1], "SIGKILL");
	});

	test("SSE stream closing before idle reports a crash without checking the return gate", async () => {
		const sseStream = new FakeSseStream();
		const fakeFetch = makeFakeFetch(sseStream);
		const kill = vi.fn();
		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: fakeFetch,
			killFn: kill,
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(
			makeConfig({
				returnHook: { bridgeToken: "test", mcpUrl: "http://localhost/mcp", forceBudget: 1 },
			}),
		);
		sseStream.close();

		const events = [];
		for await (const event of adapter.streamEvents(handle)) events.push(event);

		expect(events).toEqual([expect.objectContaining({ type: "error" })]);
		expect(fakeFetch.mock.calls.some(([url]) => String(url).endsWith("/return-status"))).toBe(
			false,
		);
		expect((await adapter.stopSession(handle)).outcome).toBe("crashed");
		expect(kill).toHaveBeenCalledTimes(1);
	});

	test("failed event subscription rejects startup and releases the server", async () => {
		const fetch = makeFakeFetch(new FakeSseStream());
		const kill = vi.fn();
		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: (url, init) =>
				String(url).includes("/event?")
					? Promise.resolve(new Response(null, { status: 503 }))
					: fetch(url, init),
			killFn: kill,
			xdgConfigHome: xdgCfgDir,
		});

		await expect(adapter.startSession(makeConfig())).rejects.toThrow("HTTP 503");
		expect(fetch.mock.calls.some(([url]) => String(url).includes("/prompt_async"))).toBe(false);
		expect(kill).toHaveBeenCalledTimes(1);
	});

	test("return gate emits a crash when the follow-up prompt fails", async () => {
		const sseStream = new FakeSseStream();
		let promptCount = 0;

		const fetchFn = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
			const urlStr = String(url);
			if (
				urlStr.includes("/session?") &&
				!urlStr.includes("/session/") &&
				init?.method === "POST"
			) {
				return new Response(JSON.stringify({ id: "ses_gate_failed" }), { status: 200 });
			}
			if (urlStr.includes("/session/ses_gate_failed/prompt_async") && init?.method === "POST") {
				promptCount++;
				if (promptCount >= 2) {
					// Follow-up prompt fails — server gone.
					return new Response("server gone", { status: 503 });
				}
				return new Response(null, { status: 204 });
			}
			if (urlStr.includes("/event?")) {
				return new Response(sseStream.asReadableStream(), {
					status: 200,
					headers: { "Content-Type": "text/event-stream" },
				});
			}
			if (urlStr.includes("/return-status")) {
				// Gate always returns a force message — session must never reach "completed".
				return new Response("Please complete the task.", { status: 200 });
			}
			return new Response("ok", { status: 200 });
		});

		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: fetchFn as typeof globalThis.fetch,
			killFn: vi.fn(),
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(
			makeConfig({
				returnHook: {
					bridgeToken: "test-tok",
					mcpUrl: "http://localhost:9/api/mcp/x",
					forceBudget: 5,
				},
			}),
		);

		// session.idle triggers the gate; follow-up POST returns 503.
		setImmediate(() => sseStream.pushEvent("session.idle", { sessionID: "ses_gate_failed" }));

		const events = [];
		for await (const event of adapter.streamEvents(handle)) events.push(event);

		expect(events).toEqual([expect.objectContaining({ type: "error" })]);
		expect(promptCount).toBe(2);

		const result = await adapter.stopSession(handle);
		expect(result.outcome).toBe("crashed");
	});

	test("killing a starting server rejects its pending start and leaves the replacement usable", async () => {
		const sse = new FakeSseStream();
		const fetch = makeFakeFetch(sse);
		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: fetch,
			killFn: vi.fn(),
			xdgConfigHome: xdgCfgDir,
		});

		const first = adapter.startSession(makeConfig()).catch((error: unknown) => error);
		adapter.killServer();
		const handle = await adapter.startSession(makeConfig());
		expect(await first).toBeInstanceOf(Error);

		expect(await adapter.deliver(handle, "continue")).toBe("delivered");
		expect(fetch.mock.calls.filter(([url]) => String(url).includes("/session?"))).toHaveLength(1);
		await adapter.stopSession(handle);
	});

	test("a stream closing during the return check prevents the follow-up", async () => {
		const sse = new FakeSseStream();
		const fetch = makeFakeFetch(sse);
		const gateStarted = deferred<void>();
		const gateResponse = deferred<Response>();
		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: (url, init) => {
				if (String(url).endsWith("/return-status")) {
					gateStarted.resolve();
					return gateResponse.promise;
				}
				return fetch(url, init);
			},
			killFn: vi.fn(),
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(
			makeConfig({
				returnHook: { bridgeToken: "test", mcpUrl: "http://localhost/mcp", forceBudget: 1 },
			}),
		);
		sse.pushEvent("session.idle", { sessionID: "ses_fake123" });
		const event = adapter.streamEvents(handle)[Symbol.asyncIterator]().next();
		await gateStarted.promise;
		sse.close();
		await new Promise<void>((resolve) => setImmediate(resolve));
		gateResponse.resolve(new Response("Please complete the task."));

		expect(await event).toMatchObject({ value: { type: "error" } });
		expect(fetch.mock.calls.filter(([url]) => String(url).includes("/prompt_async"))).toHaveLength(
			1,
		);
		expect((await adapter.stopSession(handle)).outcome).toBe("crashed");
	});

	test("an answer dispatched before idle can finish even if idle beats its HTTP response", async () => {
		const sse = new FakeSseStream();
		const fetch = makeFakeFetch(sse);
		const answerResponse = deferred<Response>();
		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: (url, init) =>
				String(init?.body).includes("answer") ? answerResponse.promise : fetch(url, init),
			killFn: vi.fn(),
			xdgConfigHome: xdgCfgDir,
		});
		let waiting = true;
		const handle = await adapter.startSession({ ...makeConfig(), holdOpen: () => waiting });
		const ended = (async () => {
			for await (const _ of adapter.streamEvents(handle)) {
			}
			await adapter.stopSession(handle);
		})();
		const delivered = adapter.deliver(handle, "answer", () => {
			waiting = false;
		});
		sse.pushEvent("session.idle", { sessionID: "ses_fake123" });
		await new Promise<void>((resolve) => setImmediate(resolve));
		answerResponse.resolve(new Response(null, { status: 204 }));
		expect(await delivered).toBe("delivered");
		await ended;
	});

	test("a return check from before an answer cannot force the answered turn", async () => {
		const sse = new FakeSseStream();
		const fetch = makeFakeFetch(sse);
		const gateStarted = deferred<void>();
		const staleResponse = deferred<Response>();
		let waiting = false;
		let gateCalls = 0;
		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: async (url, init) => {
				if (String(url).endsWith("/return-status")) {
					if (++gateCalls === 1) {
						gateStarted.resolve();
						return staleResponse.promise;
					}
					return new Response();
				}
				if (String(url).includes("/prompt_async")) {
					sse.pushEvent("session.idle", { sessionID: "ses_fake123" });
				}
				return fetch(url, init);
			},
			killFn: vi.fn(),
			xdgConfigHome: xdgCfgDir,
		});
		const handle = await adapter.startSession({
			...makeConfig({
				returnHook: { bridgeToken: "test", mcpUrl: "http://localhost/mcp", forceBudget: 1 },
			}),
			holdOpen: () => waiting,
		});
		const drained = adapter.streamEvents(handle)[Symbol.asyncIterator]().next();
		await gateStarted.promise;
		waiting = true;
		expect(
			await adapter.deliver(handle, "answer", () => {
				waiting = false;
			}),
		).toBe("delivered");
		await new Promise<void>((resolve) => setImmediate(resolve));
		staleResponse.resolve(new Response("Return the original turn."));
		expect(await drained).toEqual({ done: true, value: undefined });
		expect(fetch.mock.calls.filter(([url]) => String(url).includes("/prompt_async"))).toHaveLength(
			2,
		);
		expect(gateCalls).toBe(2);
		await adapter.stopSession(handle);
	});

	test("subscribes before sending an opening prompt that finishes immediately", async () => {
		const sse = new FakeSseStream();
		const fetch = makeFakeFetch(sse);
		let subscribed = false;
		let subscribedAtPrompt = false;
		const adapter = new OpenCodeServeAdapter({
			spawnFn: makeFakeSpawn(),
			fetchFn: (url, init) => {
				if (String(url).includes("/event?")) subscribed = true;
				if (String(url).includes("/prompt_async")) {
					subscribedAtPrompt = subscribed;
					sse.pushEvent("session.idle", { sessionID: "ses_fake123" });
				}
				return fetch(url, init);
			},
			killFn: vi.fn(),
			xdgConfigHome: xdgCfgDir,
		});

		const handle = await adapter.startSession(makeConfig());
		expect(subscribedAtPrompt).toBe(true);
		for await (const _ of adapter.streamEvents(handle)) {
		}
		expect((await adapter.stopSession(handle)).outcome).toBe("completed");
	});

	test.each([
		{ responseStatus: 204, delivery: "delivered", outcome: "completed" },
		{ responseStatus: 503, delivery: "unsupported", outcome: "crashed" },
	])(
		"an idle waiting run uses the replacement server for an answer (HTTP $responseStatus)",
		async ({ responseStatus, delivery, outcome }) => {
			const waitingEvents = new FakeSseStream();
			const otherEvents = new FakeSseStream();
			const resumedEvents = new FakeSseStream();
			const streams = [waitingEvents, otherEvents, resumedEvents];
			const firstSpawn = makeFakeSpawn(19820);
			const nextSpawn = makeFakeSpawn(19821);
			const spawnFn = vi.fn().mockImplementationOnce(firstSpawn).mockImplementation(nextSpawn);
			const killFn = vi.fn();
			let waiting = true;
			const answerPosted = deferred<void>();
			const answerResponse = deferred<Response>();
			const fetchFn = vi.fn(async (input: RequestInfo | URL) => {
				const url = new URL(String(input));
				if (url.pathname === "/session") {
					const id = url.searchParams.get("directory") === "/waiting" ? "waiting" : "other";
					return Response.json({ id });
				}
				if (url.pathname === "/event") {
					return new Response(streams.shift()?.asReadableStream());
				}
				if (url.port === "19821" && url.pathname === "/session/waiting/prompt_async") {
					answerPosted.resolve();
					return answerResponse.promise;
				}
				return new Response(null, { status: 204 });
			});
			const adapter = new OpenCodeServeAdapter({
				spawnFn: spawnFn as unknown as typeof spawn,
				killFn,
				fetchFn,
				xdgConfigHome: xdgCfgDir,
			});
			const held = await adapter.startSession({
				...makeConfig({ sandboxPath: "/waiting" }),
				holdOpen: () => waiting,
			});
			const other = await adapter.startSession(makeConfig());
			const heldEvents = adapter.streamEvents(held)[Symbol.asyncIterator]();
			const nextHeldEvent = heldEvents.next();
			waitingEvents.pushEvent("session.idle", { sessionID: "waiting" });
			otherEvents.pushEvent("session.idle", { sessionID: "other" });
			for await (const _ of adapter.streamEvents(other)) {
			}
			expect(killFn).not.toHaveBeenCalled();
			await adapter.stopSession(other);
			expect(killFn).toHaveBeenCalledTimes(1);

			const delivered = adapter.deliver(held, "answer", () => {
				waiting = false;
			});
			await answerPosted.promise;
			expect(fetchFn).toHaveBeenLastCalledWith(
				"http://127.0.0.1:19821/session/waiting/prompt_async?directory=%2Fwaiting",
				expect.objectContaining({
					body: JSON.stringify({ parts: [{ type: "text", text: "answer" }] }),
				}),
			);
			waitingEvents.close();
			resumedEvents.pushEvent("session.idle", { sessionID: "waiting" });
			await new Promise<void>((resolve) => setImmediate(resolve));
			expect(killFn).toHaveBeenCalledTimes(1);
			answerResponse.resolve(new Response(null, { status: responseStatus }));
			expect(await delivered).toBe(delivery);
			const events = [];
			for (let event = await nextHeldEvent; !event.done; event = await heldEvents.next()) {
				events.push(event.value);
			}
			expect(events).toEqual(
				responseStatus === 204
					? []
					: [
							{
								type: "error",
								code: "OpenCodeTransportError",
								message: "OpenCode answer prompt failed: Error: HTTP 503",
							},
						],
			);
			expect((await adapter.stopSession(held)).outcome).toBe(outcome);
			expect(killFn).toHaveBeenCalledTimes(2);
		},
	);

	test("server auto-killed when last session ends", async () => {
		const killSpy = vi.fn();

		// Two separate SSE streams — one per /event subscription (routed by call count).
		const sseStream1 = new FakeSseStream();
		const sseStream2 = new FakeSseStream();
		let sessionIdx = 0;
		let eventCallCount = 0;

		const fakeFetch = vi.fn(async (url: RequestInfo | URL, init?: RequestInit) => {
			const urlStr = String(url);
			if (
				urlStr.includes("/session?") &&
				!urlStr.includes("/session/") &&
				init?.method === "POST"
			) {
				sessionIdx++;
				const id = `ses_s${sessionIdx}`;
				return new Response(JSON.stringify({ id }), { status: 200 });
			}
			if (urlStr.includes("/prompt_async") && init?.method === "POST") {
				return new Response(null, { status: 204 });
			}
			if (urlStr.includes("/event?")) {
				// Each /event subscription gets its own stream (first call → stream1, second → stream2).
				eventCallCount++;
				const stream = eventCallCount === 1 ? sseStream1 : sseStream2;
				return new Response(stream.asReadableStream(), {
					status: 200,
					headers: { "Content-Type": "text/event-stream" },
				});
			}
			return new Response("ok", { status: 200 });
		}) as typeof globalThis.fetch;

		const fakeSpawn = makeFakeSpawn(19803);
		const adapter = new OpenCodeServeAdapter({
			spawnFn: fakeSpawn,
			killFn: killSpy,
			fetchFn: fakeFetch,
			xdgConfigHome: xdgCfgDir,
		});

		const handle1 = await adapter.startSession(makeConfig({ sessionId: "s1" }));
		const handle2 = await adapter.startSession(makeConfig({ sessionId: "s2" }));

		// Close first stream and stop first session
		sseStream1.close();
		for await (const _ of adapter.streamEvents(handle1)) {
			// drain
		}
		await adapter.stopSession(handle1);
		expect(
			killSpy,
			"server must stay alive when second session is still running",
		).not.toHaveBeenCalled();

		// Close second stream and stop second session
		sseStream2.close();
		for await (const _ of adapter.streamEvents(handle2)) {
			// drain
		}
		await adapter.stopSession(handle2);
		expect(killSpy, "server must be killed after last session ends").toHaveBeenCalledWith(
			99999,
			"SIGKILL",
		);
	});
});
