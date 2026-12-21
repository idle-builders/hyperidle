import { expect, test, vi } from "vitest";
import { connectRunnerControl } from "../runner-control.js";

function setup() {
	let receive!: (event: { data: unknown }) => Promise<void>;
	const postMessage = vi.fn();
	const held = new Set<string>();
	const takeAgent = vi.fn(async (id: string) => {
		held.add(id);
	});
	const shutdown = vi.fn();
	const error = vi.fn();
	const stop = connectRunnerControl(
		{
			takeAgent,
			heldAgentIds: () => [...held],
			movedAwayAgentIds: () => (held.has("a") ? [] : ["a"]),
		},
		{ error },
		shutdown,
		{
			on: (_, handler) => {
				receive = handler;
			},
			postMessage,
		},
	);
	return {
		send: (data: unknown) => receive({ data }),
		postMessage,
		takeAgent,
		shutdown,
		error,
		stop,
	};
}

test("queries and completed takes reply with current ownership and the caller's id", async () => {
	const { send, postMessage } = setup();
	await send({ type: "state", agentId: "a", reqId: "before" });
	await send({ type: "take", agentId: "a", reqId: "after" });
	expect(postMessage.mock.calls).toEqual([
		[{ type: "state", reqId: "before", held: false, movedAway: true }],
		[{ type: "state", reqId: "after", held: true, movedAway: false }],
	]);
});

test("failed take logs the error and still replies with actual ownership", async () => {
	const { send, postMessage, takeAgent, error } = setup();
	takeAgent.mockRejectedValueOnce(new Error("offline"));
	await send({ type: "take", agentId: "a", reqId: "failed" });
	expect(error).toHaveBeenCalledWith("runner.takeAgent failed", {
		agentId: "a",
		error: "Error: offline",
	});
	expect(postMessage.mock.calls).toEqual([
		[{ type: "state", reqId: "failed", held: false, movedAway: true }],
	]);
});

test.each([undefined, ""])(
	"take with request id %j runs without an unsolicited reply",
	async (reqId) => {
		const { send, postMessage, takeAgent } = setup();
		await send({ type: "take", agentId: "a", reqId });
		expect(takeAgent).toHaveBeenCalledWith("a");
		expect(postMessage).not.toHaveBeenCalled();
	},
);

test.each(["desktop", "SIGTERM"])(
	"shutdown from %s stops accepting commands once",
	async (source) => {
		const { send, stop, shutdown, takeAgent, postMessage } = setup();
		if (source === "desktop") await send({ type: "shutdown" });
		else stop(source);
		await send({ type: "shutdown" });
		stop("SIGINT");
		await send({ type: "take", agentId: "a", reqId: "late" });
		await send({ type: "state", agentId: "a", reqId: "late" });
		expect(shutdown.mock.calls).toEqual([[source]]);
		expect(takeAgent).not.toHaveBeenCalled();
		expect(postMessage).not.toHaveBeenCalled();
	},
);

test("ignores malformed messages and state queries without a request id", async () => {
	const { send, postMessage, takeAgent, shutdown } = setup();
	for (const message of [
		null,
		"bad",
		{},
		{ type: "unknown", agentId: "a", reqId: "1" },
		{ type: "take", agentId: 123, reqId: "2" },
		{ type: "state", agentId: "a" },
		{ type: "state", agentId: "a", reqId: 42 },
	]) {
		await send(message);
	}
	expect(takeAgent).not.toHaveBeenCalled();
	expect(postMessage).not.toHaveBeenCalled();
	expect(shutdown).not.toHaveBeenCalled();
});

test("shutdown during an in-flight take suppresses the late reply", async () => {
	let finishTake!: () => void;
	const { send, takeAgent, postMessage, shutdown } = setup();
	takeAgent.mockImplementationOnce(
		() =>
			new Promise<void>((resolve) => {
				finishTake = resolve;
			}),
	);
	const taking = send({ type: "take", agentId: "a", reqId: "in-flight" });
	await send({ type: "shutdown" });
	finishTake();
	await taking;
	expect(shutdown).toHaveBeenCalledWith("desktop");
	expect(postMessage).not.toHaveBeenCalled();
});

test("standalone mode without a parent port still deduplicates shutdown", () => {
	const shutdown = vi.fn();
	const stop = connectRunnerControl(
		{ takeAgent: vi.fn(), heldAgentIds: () => [], movedAwayAgentIds: () => [] },
		{ error: vi.fn() },
		shutdown,
		undefined,
	);
	stop("SIGTERM");
	stop("SIGINT");
	expect(shutdown.mock.calls).toEqual([["SIGTERM"]]);
});
