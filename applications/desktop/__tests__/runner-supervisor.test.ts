import { EventEmitter } from "node:events";
import { afterEach, describe, expect, it, vi } from "vitest";
import { superviseRunner } from "../src/runner-restart.js";

class Runner extends EventEmitter {
	postMessage = vi.fn();
	kill = vi.fn(() => true);
}

function startSupervisor() {
	vi.useFakeTimers();
	const children: Runner[] = [];
	const notify = vi.fn();
	const stop = superviseRunner(
		() => {
			const child = new Runner();
			children.push(child);
			return child;
		},
		notify,
		vi.fn(),
	);
	function exit(code: number): void {
		children.at(-1)?.emit("exit", code);
	}
	return { children, notify, stop, exit };
}

afterEach(() => vi.useRealTimers());

describe("runner supervision", () => {
	it("backs off up to 30 s, then notifies once and stops after seven quick exits", () => {
		const { children, notify, exit } = startSupervisor();
		for (const [index, delay] of [1_000, 2_000, 4_000, 8_000, 16_000, 30_000].entries()) {
			exit(1);
			vi.advanceTimersByTime(delay - 1);
			expect(children).toHaveLength(index + 1);
			vi.advanceTimersByTime(1);
			expect(children).toHaveLength(index + 2);
		}
		expect(notify).not.toHaveBeenCalled();
		exit(0);
		vi.advanceTimersByTime(120_000);
		expect(notify).toHaveBeenCalledOnce();
		expect(children).toHaveLength(7);
	});

	it("resets the quick-exit count after a healthy run", () => {
		const { children, notify, exit } = startSupervisor();
		for (const delay of [1_000, 2_000, 4_000, 8_000]) {
			exit(1);
			vi.advanceTimersByTime(delay);
		}
		vi.advanceTimersByTime(10_000);
		exit(1);
		vi.advanceTimersByTime(1_000);
		exit(1);
		vi.advanceTimersByTime(1_000);
		expect(children).toHaveLength(7);
		expect(notify).not.toHaveBeenCalled();
	});

	it("cancels a pending restart when stopped", async () => {
		const { children, stop, exit } = startSupervisor();
		exit(1);
		await stop();
		vi.advanceTimersByTime(10_000);
		expect(children).toHaveLength(1);
	});

	it.each([false, true])("waits for exit or the deadline (timeout=%s)", async (timeout) => {
		const { children, stop, exit } = startSupervisor();
		const [child] = children;
		const finished = vi.fn();
		const stopping = stop();
		void stopping.then(finished);
		expect(stop()).toBe(stopping);
		expect(child?.postMessage).toHaveBeenCalledExactlyOnceWith({ type: "shutdown" });
		await vi.advanceTimersByTimeAsync(2_999);
		expect(finished).not.toHaveBeenCalled();
		if (timeout) await vi.advanceTimersByTimeAsync(1);
		else exit(0);
		await stopping;
		expect(child?.kill).toHaveBeenCalledTimes(timeout ? 1 : 0);
		vi.advanceTimersByTime(10_000);
		expect(children).toHaveLength(1);
	});
});
