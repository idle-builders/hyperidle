import type { HarnessAdapter } from "@hyperidle/harness-protocol";
import { describe, expect, it, vi } from "vitest";
import { sessionRunRegistry } from "../session-run-registry.js";

const unusedAdapter: HarnessAdapter = {
	startSession: vi.fn(),
	streamEvents: vi.fn(),
	stopSession: vi.fn(),
	getCapabilities: vi.fn(),
};

describe("sessionRunRegistry — abort", () => {
	it("stops the replacement handle and clears it on deregistration", async () => {
		const firstStop = vi.fn<HarnessAdapter["stopSession"]>();
		const secondStop = vi.fn<HarnessAdapter["stopSession"]>();
		const firstSignal = vi.fn();
		const secondSignal = vi.fn();
		const secondHandle = { sessionId: "replacement" };
		const sessionId = "replaced-session";
		sessionRunRegistry.register(sessionId, {
			signalAbort: firstSignal,
			handle: { sessionId: "original" },
			adapter: { ...unusedAdapter, stopSession: firstStop },
		});
		const release = sessionRunRegistry.register(sessionId, {
			signalAbort: secondSignal,
			handle: secondHandle,
			adapter: { ...unusedAdapter, stopSession: secondStop },
		});
		try {
			expect(await sessionRunRegistry.abort(sessionId, "stop")).toBe(true);
			expect(firstSignal).not.toHaveBeenCalled();
			expect(firstStop).not.toHaveBeenCalled();
			expect(secondSignal).toHaveBeenCalledExactlyOnceWith("stop");
			expect(secondStop).toHaveBeenCalledExactlyOnceWith(secondHandle);
		} finally {
			release();
		}
		expect(await sessionRunRegistry.abort(sessionId, "stop")).toBe(false);
	});
});

describe("sessionRunRegistry — deliver", () => {
	it("calls the session's deliver fn and returns its result", async () => {
		const deliverFn = async (_text: string) => "delivered" as const;
		const release = sessionRunRegistry.register("s1", {
			signalAbort: () => {},
			handle: { sessionId: "s1" },
			adapter: unusedAdapter,
			deliver: deliverFn,
		});

		const result = await sessionRunRegistry.deliverToSession("s1", "hello");
		expect(result).toBe("delivered");
		release();
	});

	it("returns not_found for missing session", async () => {
		const result = await sessionRunRegistry.deliverToSession("no-such-session", "hello");
		expect(result).toBe("not_found");
	});

	it("returns unsupported when session has no deliver fn", async () => {
		const release = sessionRunRegistry.register("s2", {
			signalAbort: () => {},
			handle: { sessionId: "s2" },
			adapter: unusedAdapter,
		});

		const result = await sessionRunRegistry.deliverToSession("s2", "hello");
		expect(result).toBe("unsupported");
		release();
	});
});

describe("sessionRunRegistry — deliverToConversation", () => {
	it("resolves via secondary index and delivers", async () => {
		const deliverFn = async (_text: string) => "delivered" as const;
		const release = sessionRunRegistry.register("s3", {
			signalAbort: () => {},
			handle: { sessionId: "s3" },
			adapter: unusedAdapter,
			deliver: deliverFn,
			agentId: "agent-1",
			threadId: "thread-1",
		});

		const result = await sessionRunRegistry.deliverToConversation("agent-1", "thread-1", "ping");
		expect(result).toBe("delivered");
		release();
	});

	it("delivers a plain message to the replacement when the older session ends", async () => {
		const deliver = vi.fn(async () => "delivered" as const);
		const entry = {
			signalAbort: () => {},
			handle: { sessionId: "thread-run" },
			adapter: unusedAdapter,
			deliver,
			agentId: "agent-replacement",
			threadId: "thread-replacement",
		};
		const older = sessionRunRegistry.register("older-run", entry);
		const newer = sessionRunRegistry.register("newer-run", entry);
		older();
		try {
			expect(
				await sessionRunRegistry.deliverToConversation(entry.agentId, entry.threadId, "hello"),
			).toBe("delivered");
			expect(deliver).toHaveBeenCalledExactlyOnceWith("hello", false);
		} finally {
			newer();
		}
	});

	it("returns not_found when no session for that conversation", async () => {
		const result = await sessionRunRegistry.deliverToConversation("agent-x", "thread-x", "ping");
		expect(result).toBe("not_found");
	});

	it("stops routing after release", async () => {
		const deliverFn = async (_text: string) => "delivered" as const;
		const release = sessionRunRegistry.register("s4", {
			signalAbort: () => {},
			handle: { sessionId: "s4" },
			adapter: unusedAdapter,
			deliver: deliverFn,
			agentId: "agent-2",
			threadId: "thread-2",
		});
		release();

		const result = await sessionRunRegistry.deliverToConversation("agent-2", "thread-2", "ping");
		expect(result).toBe("not_found");
	});
});

it("routes only to the newest live registration for an exact conversation", async () => {
	const registry = sessionRunRegistry;
	const entry = {
		adapter: unusedAdapter,
		handle: { sessionId: "id" },
		signalAbort: () => {},
		agentId: "a:b",
		threadId: "c",
		deliver: vi.fn(async () => "delivered" as const),
	};
	const first = registry.register("id", entry);
	const current = registry.register("id", { ...entry, threadId: "d" });
	const temporary = registry.register("temporary", {
		...entry,
		threadId: "d",
		deliver: async () => "unsupported" as const,
	});
	try {
		expect(await registry.deliverToConversation("a:b", "c", "old")).toBe("not_found");
		first();
		expect(await registry.deliverToConversation("a:b", "d", "busy")).toBe("unsupported");
		temporary();
		expect(await registry.deliverToConversation("a", "b:d", "wrong")).toBe("not_found");
		expect(await registry.deliverToConversation("a:b", "d", "back")).toBe("delivered");
		expect(entry.deliver).toHaveBeenCalledExactlyOnceWith("back", false);
	} finally {
		temporary();
		current();
	}
});
