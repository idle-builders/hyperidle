import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import type { HyperIdleDb } from "@hyperidle/db";
import { sql } from "drizzle-orm";
import { Hono } from "hono";
import { afterAll, afterEach, beforeEach, describe, expect, vi } from "vitest";
import { test } from "../__testing__/test-fixtures.js";

import { serverFetch } from "../server.js";

vi.hoisted(() => vi.resetModules());

const shutdown = vi.hoisted(() => {
	const state = {
		events: [] as string[],
		failures: new Set<string>(),
		nextOwnedDb: null as HyperIdleDb | null,
	};
	const phase = async (name: string): Promise<void> => {
		state.events.push(name);
		await Promise.resolve();
		if (state.failures.has(name)) throw new Error(`${name} failed`);
	};
	const phaseSync = (name: string): void => {
		state.events.push(name);
		if (state.failures.has(name)) throw new Error(`${name} failed`);
	};
	return { state, phase, phaseSync };
});

vi.mock("../app.js", async (importOriginal) => {
	const actual = await importOriginal<typeof import("../app.js")>();
	return {
		...actual,
		disposeApp: async (app: Parameters<typeof actual.disposeApp>[0]) => {
			shutdown.phaseSync("detach");
			await actual.disposeApp(app);
			shutdown.phaseSync("app-domain");
		},
	};
});

vi.mock("../routes/ws.js", async (importOriginal) => {
	const actual = await importOriginal<typeof import("../routes/ws.js")>();
	return {
		...actual,
		registerWsRoute: () => () => shutdown.phaseSync("websocket"),
	};
});

vi.mock("@hono/node-server", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@hono/node-server")>();
	return {
		...actual,
		serve: () => ({
			close: (done?: (error?: Error) => void) => {
				void shutdown.phase("http").then(
					() => done?.(),
					(error: Error) => done?.(error),
				);
			},
			address: () => ({ address: "127.0.0.1", family: "IPv4", port: 0 }),
			// `createServer` awaits the socket being bound before it returns a
			// handle (binding is async whenever a hostname is given). This fake
			// stands in for an already-listening server, so it reports the state
			// a real one would — otherwise the fake, not the server, would decide
			// the disposal order these tests assert.
			listening: true,
		}),
	};
});

vi.mock("@hyperidle/db", async (importOriginal) => {
	const actual = await importOriginal<typeof import("@hyperidle/db")>();
	return {
		...actual,
		startDatabaseBackups: () => () => shutdown.phase("backup"),
		createPgliteDb: async () => {
			if (!shutdown.state.nextOwnedDb) throw new Error("owned test database not supplied");
			return {
				db: shutdown.state.nextOwnedDb,
				runExclusive: async <T>(fn: () => Promise<T>) => fn(),
				close: async () => {
					await shutdown.phase("owned-db");
				},
			};
		},
	};
});

afterAll(() => {
	vi.doUnmock("../app.js");
	vi.doUnmock("../routes/ws.js");
	vi.doUnmock("@hono/node-server");
	vi.doUnmock("@hyperidle/db");
	vi.resetModules();
});

import { createServer, type ServerHandle } from "@hyperidle/remote-server/create-server";

type AsyncServerHandle = Omit<ServerHandle, "dispose"> & {
	dispose(): Promise<void>;
};

const expectedPhases = ["http", "websocket", "backup", "detach", "app-domain", "owned-db"] as const;

async function bootOwnedServer(db: HyperIdleDb): Promise<AsyncServerHandle> {
	shutdown.state.nextOwnedDb = db;
	return createServer(0, {}) as Promise<AsyncServerHandle>;
}

describe("ordered asynchronous server disposal", () => {
	let dataRoot: string | undefined;

	beforeEach(() => {
		shutdown.state.events.length = 0;
		shutdown.state.failures.clear();
		shutdown.state.nextOwnedDb = null;
		vi.stubEnv("HYPERIDLE_API_KEY", "test-key-server-disposal");
		vi.stubEnv("HYPERIDLE_PROFILE", "laptop");
		// Backups and plugin installs use sibling paths, so isolate the parent directory.
		dataRoot = mkdtempSync(path.join(tmpdir(), "hyperidle-server-disposal-"));
		const dataDir = path.join(dataRoot, "hyperidle-pg");
		mkdirSync(dataDir);
		vi.stubEnv("DATABASE_URL", dataDir);
	});

	afterEach(async () => {
		await new Promise<void>((resolve) => setImmediate(resolve));
		await new Promise<void>((resolve) => setImmediate(resolve));
		vi.unstubAllEnvs();
		if (dataRoot) {
			rmSync(dataRoot, { recursive: true, force: true });
			dataRoot = undefined;
		}
	});

	test("runs all shutdown phases exactly once in the required order", async ({ db }) => {
		const server = await bootOwnedServer(db);

		await server.dispose();

		expect(shutdown.state.events).toEqual(expectedPhases);
	});

	test("returns one shared promise and does not repeat phases across concurrent disposal", async ({
		db,
	}) => {
		const server = await bootOwnedServer(db);

		const first = server.dispose();
		const second = server.dispose();
		expect(shutdown.state.events).toEqual(["http", "websocket", "backup"]);
		await first;

		expect(first).toBeInstanceOf(Promise);
		expect(second).toBe(first);
		expect(shutdown.state.events).toEqual(expectedPhases);
	});

	test("continues after failures and rejects one ordered phase-tagged AggregateError", async ({
		db,
	}) => {
		const server = await bootOwnedServer(db);
		shutdown.state.failures.add("app-domain");
		shutdown.state.failures.add("http");
		shutdown.state.failures.add("backup");

		const error = await Promise.resolve()
			.then(() => server.dispose())
			.catch((cause: unknown) => cause);

		expect(shutdown.state.events).toEqual(expectedPhases);
		expect(error).toBeInstanceOf(AggregateError);
		expect((error as AggregateError).errors).toEqual([
			{ phase: "http", cause: expect.any(Error) },
			{ phase: "backup", cause: expect.any(Error) },
			{ phase: "app-domain", cause: expect.any(Error) },
		]);
	});

	test("never closes an injected database", async ({ db }) => {
		shutdown.state.events.length = 0;
		const server = (await createServer(0, { db })) as AsyncServerHandle;

		await server.dispose();
		expect(shutdown.state.events).toEqual(["http", "websocket", "detach", "app-domain"]);
		await expect(db.execute(sql`select 1`)).resolves.toBeDefined();
	});
});

test("drains HTTP handlers even when their client has already disconnected", async () => {
	const app = new Hono();
	let release!: () => void;
	const gate = new Promise<void>((resolve) => {
		release = resolve;
	});
	app.get("/api/held", async (c) => {
		await gate;
		return c.text("done");
	});
	const { fetch: serve, stop } = serverFetch(app, { disposers: [] });
	const held = serve(new Request("http://localhost/api/held"));
	let drained = false;
	const done = stop().then(() => {
		drained = true;
	});
	await new Promise<void>((resolve) => setImmediate(resolve));
	const early = drained;
	release();
	await Promise.all([done, held]);
	expect(early).toBe(false);
	expect((await serve(new Request("http://localhost/api/held"))).status).toBe(503);
});
