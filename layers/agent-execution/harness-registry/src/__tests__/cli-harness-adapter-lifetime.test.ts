import type { ChildProcess } from "node:child_process";
import { EventEmitter } from "node:events";
import type { SessionConfig } from "@hyperidle/harness-protocol";
import { expect, test, vi } from "vitest";
import { CliHarnessAdapter, stopAllLiveHarnessSessions } from "../cli-harness-adapter.js";

const config: SessionConfig = {
	sandboxPath: "/workspace",
	sessionId: "run",
	assembledPrompt: "Do the task.",
	modelTier: "workhorse",
	tools: [],
};

function setup() {
	const spawnFn = vi.fn();
	const killFn = vi.fn();
	const adapter = new CliHarnessAdapter(
		{ binary: "claude", args: [], envMap: {}, envAllowlist: [], eventFormat: "ndjson" },
		{ spawnFn, killFn },
	);
	const sweep = vi.spyOn(adapter, "killAllLiveSessionGroups");

	function nextChild(pid?: number) {
		const child = Object.assign(new EventEmitter(), { pid }) as ChildProcess;
		// Keep the fake safe even if the adapter fails to register an error listener.
		child.on("error", () => {});
		spawnFn.mockReturnValueOnce(child);
		return child;
	}

	function sweepCalls() {
		sweep.mockClear();
		stopAllLiveHarnessSessions();
		return sweep.mock.calls.length;
	}

	return { adapter, killFn, nextChild, sweepCalls };
}

test("the exit sweep visits an adapter only while it has live sessions", async () => {
	const listenerCount = process.listenerCount("exit");
	const alreadyRegistered = process.listeners("exit").includes(stopAllLiveHarnessSessions);
	const { adapter, killFn, nextChild, sweepCalls } = setup();
	const registeredCount = process.listenerCount("exit");
	setup();
	expect(process.listenerCount("exit") - registeredCount).toBe(0);
	expect(registeredCount).toBe(listenerCount + Number(!alreadyRegistered));
	expect(sweepCalls()).toBe(0);

	const started = nextChild(101);
	const startedHandle = await adapter.startSession(config);
	const assignedId = adapter.getNativeSessionId(startedHandle);
	expect(assignedId).toMatch(/^[a-f0-9-]{36}$/);
	const resumed = nextChild(102);
	const handle = await adapter.resumeSession("native", "Continue.", config);
	expect(sweepCalls()).toBe(1);
	expect(killFn.mock.calls).toEqual([
		[-101, "SIGKILL"],
		[-102, "SIGKILL"],
	]);

	started.emit("exit", 0, null);
	await adapter.stopSession(startedHandle);
	expect(adapter.getNativeSessionId(startedHandle)).toBe(assignedId);
	killFn.mockClear();
	expect(sweepCalls()).toBe(1);
	expect(killFn.mock.calls).toEqual([[-102, "SIGKILL"]]);

	const stopped = adapter.stopSession(handle);
	expect(killFn).toHaveBeenLastCalledWith(-102, "SIGTERM");
	expect(sweepCalls()).toBe(1);
	resumed.emit("exit", 0, null);
	await stopped;
	expect(sweepCalls()).toBe(0);

	const reused = nextChild(103);
	await adapter.startSession(config);
	expect(sweepCalls()).toBe(1);
	reused.emit("exit", 0, null);
	expect(sweepCalls()).toBe(0);
	expect(process.listenerCount("exit")).toBe(registeredCount);
});

test.each([
	{ method: "start", code: "ENOENT" },
	{ method: "resume", code: "EACCES" },
])("failed $method spawn ($code) releases the adapter", async ({ method, code }) => {
	const { adapter, nextChild, sweepCalls } = setup();
	const child = nextChild();
	const session =
		method === "start"
			? adapter.startSession(config)
			: adapter.resumeSession("native", "Continue.", config);
	const result = expect(session).rejects.toThrow(code === "ENOENT" ? "binary not found" : code);
	child.emit("error", Object.assign(new Error(code), { code }));
	await result;
	expect(sweepCalls()).toBe(0);

	const reused = nextChild(101);
	await adapter.startSession(config);
	reused.emit("exit", 0, null);
	expect(sweepCalls()).toBe(0);
});
