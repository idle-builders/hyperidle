import { acquireTestDbLease } from "@hyperidle/db/test-fixtures";
import { EventBus } from "@hyperidle/event-bus";
import { Hono } from "hono";
import { expect, test } from "vitest";
import { createTestApp } from "../__testing__/test-utils.js";
import { disposeApp, registerAppDisposers } from "../app.js";

test("a fixture-owned test app boots and disposes cleanly without orchestration", async () => {
	const lease = await acquireTestDbLease();
	const eventBus = new EventBus();
	const app = await createTestApp({ db: lease.db, eventBus });
	await disposeApp(app);

	const release = lease.release();
	let released = false;
	void release.then(() => {
		released = true;
	});
	await release;
	expect(released).toBe(true);
});

test("app teardown detaches every listener immediately and waits for admitted work", async () => {
	const app = new Hono();
	let release!: () => void;
	const gate = new Promise<void>((resolve) => {
		release = resolve;
	});
	const sequence: string[] = [];
	registerAppDisposers(app, [
		() => {
			sequence.push("first");
			return gate.then(() => {
				sequence.push("drained");
			});
		},
		() => {
			throw new Error("failed unsubscribe");
		},
		() => {
			sequence.push("last");
		},
	]);
	const done = disposeApp(app).finally(() => {
		sequence.push("done");
	});
	await Promise.resolve();
	const before = [...sequence];
	release();
	await expect(done).rejects.toThrow("App disposal failed");
	expect(before).toEqual(["first", "last"]);
	expect(sequence).toEqual(["first", "last", "drained", "done"]);
});
