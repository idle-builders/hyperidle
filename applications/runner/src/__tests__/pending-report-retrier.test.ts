import type { PendingSessionReport } from "@hyperidle/runner-db";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createPendingReportRetrier } from "../pending-report-retrier.js";

beforeEach(() => {
	vi.useFakeTimers();
});
afterEach(() => {
	vi.useRealTimers();
});

function setup() {
	const load = vi.fn(async (): Promise<PendingSessionReport[]> => []);
	const onError = vi.fn();
	const send = vi.fn();
	const retry = createPendingReportRetrier(
		{
			load,
			keyFor: () => "key",
			send,
			remove: vi.fn(),
			recordFailure: vi.fn(),
		},
		100,
		onError,
	);
	return { retry, load, onError, send };
}

function holdLoad(load: ReturnType<typeof setup>["load"]) {
	let release!: (rows: PendingSessionReport[]) => void;
	const pending = new Promise<PendingSessionReport[]>((resolve) => {
		release = resolve;
	});
	load.mockReturnValueOnce(pending);
	return release;
}

test("concurrent starts and triggers share one initial sweep and one timer", async () => {
	const { load, retry } = setup();
	const release = holdLoad(load);
	const start = retry.start();
	const again = retry.start();
	const trigger = retry.trigger();
	expect(load).toHaveBeenCalledTimes(1);
	release([]);
	await Promise.all([start, again, trigger]);
	await retry.start();
	await vi.advanceTimersByTimeAsync(100);
	expect(load).toHaveBeenCalledTimes(2);
	await retry.stop();
	await vi.advanceTimersByTimeAsync(200);
	expect(load).toHaveBeenCalledTimes(2);
	expect(vi.getTimerCount()).toBe(0);
});

test("shutdown during the initial load drains it without starting a timer or sending", async () => {
	const { load, retry, send } = setup();
	const release = holdLoad(load);
	const start = retry.start();
	const done = vi.fn();
	const first = retry.stop().then(done);
	const second = retry.stop().then(done);
	await retry.trigger();
	expect(done).not.toHaveBeenCalled();
	release([
		{
			sequence: 1,
			reportId: "r",
			sessionId: "s",
			agentId: "a",
			payloadJson: "{}",
			createdAt: "",
			nextRetryAt: "",
			attemptCount: 0,
		},
	]);
	await Promise.all([first, second, start]);
	expect(done).toHaveBeenCalledTimes(2);
	await retry.trigger();
	expect(load).toHaveBeenCalledTimes(1);
	expect(send).not.toHaveBeenCalled();
	expect(vi.getTimerCount()).toBe(0);
});

test("a failed sweep reports the error and allows the next attempt", async () => {
	const { load, retry, onError } = setup();
	const error = new Error("load failed");
	load.mockRejectedValueOnce(error);
	await retry.trigger();
	expect(onError).toHaveBeenCalledWith(error);
	await retry.trigger();
	expect(load).toHaveBeenCalledTimes(2);
});
