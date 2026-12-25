// The old desktop app's server for the side-by-side recording, driven by crates/parity/tests/compare.rs.
//   <old checkout>/node_modules/.bin/tsx tools/parity/old-server.mjs <old checkout> <folder>
// Loads <folder>/world.json once. Then each line on stdin starts a server on a
// fresh copy of that database (the line "empty": of the database with no one in it; matching applications/desktop/src/create-server.ts,
// including installed-plugins storage, without background backup timers) and the next line stops it.
import * as fs from "node:fs";
import * as path from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

const [old, folder] = process.argv.slice(2).map((arg) => path.resolve(arg));
const load = (file) => import(pathToFileURL(path.join(old, file)).href);
const { serve, upgradeWebSocket } = await load("node_modules/@hono/node-server/dist/index.mjs");
const { WebSocketServer } = await load("node_modules/ws/wrapper.mjs");
const { applyMigrations, createPgliteDb } = await load("framework/db/src/index.ts");
const { EventBus } = await load("framework/event-bus/src/index.ts");
const { composeApiApplication, health, registerCoreDomainServices } = await load(
	"layers/core-api/src/index.ts",
);
const { bootCoreApi } = await load("layers/core-api/src/boot.ts");
const { serverDisposer, serverFetch, waitForListening } = await load(
	"layers/core-api/src/server.ts",
);
const desktopPkg = JSON.parse(
	fs.readFileSync(path.join(old, "applications/desktop/package.json"), "utf-8"),
);
const say = (value) => process.stdout.write(`PARITY ${value}\n`);

const template = path.join(folder, "template");
const pluginsDir = path.join(folder, "installed-plugins");
const pluginsTemplate = path.join(folder, "installed-plugins-template");
if (fs.existsSync(pluginsDir)) {
	fs.cpSync(pluginsDir, pluginsTemplate, { recursive: true });
}
const world = JSON.parse(fs.readFileSync(path.join(folder, "world.json"), "utf-8"));
await applyMigrations(template, path.join(old, "framework/db/drizzle"));
const emptyTemplate = path.join(folder, "template-empty");
fs.cpSync(template, emptyTemplate, { recursive: true });
const seeded = await createPgliteDb(template);
await seeded.db.transaction(async (tx) => {
	const run = (sql) => tx.execute(sql);
	// Rows go in as they were: no triggers, no order between tables.
	await run("SET LOCAL session_replication_role = replica");
	const all = await run(`SELECT string_agg(quote_ident(tablename), ',') AS names FROM pg_tables
		WHERE schemaname = 'public'`);
	await run(`TRUNCATE ${all.rows[0].names} RESTART IDENTITY`);
	for (const [table, rows] of Object.entries(world.workspace)) {
		const columns = Object.keys(rows[0])
			.map((name) => `"${name}"`)
			.join(",");
		const json = JSON.stringify(rows).replaceAll("'", "''");
		await run(`INSERT INTO "${table}"(${columns}) SELECT ${columns}
			FROM jsonb_populate_recordset(NULL::"${table}", '${json}'::jsonb)`);
	}
});
await seeded.close();

async function startDesktopServer(db) {
	const eventBus = new EventBus();
	const coreApi = await bootCoreApi({
		db,
		eventBus,
		upgradeWebSocket,
		pluginsBaseDir: pluginsDir,
		bundledPluginsDir: path.join(old, "plugins"),
		serviceBootstrap: (ctx) => registerCoreDomainServices(ctx),
		serverVersion: desktopPkg.version,
	});
	const app = composeApiApplication({
		middleware: coreApi.middleware,
		preAuthRegistrars: [coreApi.registerPreAuthRoutes],
		apps: [coreApi.app],
	});
	// Backward-compat: /health without auth, outside the /api tree.
	app.route("/", health);
	const wss = new WebSocketServer({ noServer: true });
	const requests = serverFetch(app, coreApi);
	const httpServer = serve({
		fetch: requests.fetch,
		port: 0,
		hostname: "127.0.0.1",
		websocket: { server: wss },
	});
	await waitForListening(httpServer);
	const dispose = serverDisposer({
		requests,
		app,
		coreApi,
		wss,
		httpServer,
		stopBackups: undefined,
		dbHandle: null,
	});
	return { httpServer, dispose };
}

let running;
let cases = 0;
for await (const world of createInterface({ input: process.stdin })) {
	if (running) {
		await running.server.dispose();
		await running.database.close();
		fs.rmSync(running.copy, { recursive: true, force: true });
		if (fs.existsSync(pluginsTemplate)) {
			fs.rmSync(pluginsDir, { recursive: true, force: true });
			fs.cpSync(pluginsTemplate, pluginsDir, { recursive: true });
		}
		running = undefined;
		say("stopped");
		continue;
	}
	const copy = path.join(folder, `case-${cases++}`);
	fs.cpSync(world === "empty" ? emptyTemplate : template, copy, { recursive: true });
	const database = await createPgliteDb(copy);
	const server = await startDesktopServer(database.db);
	running = { server, database, copy };
	say(server.httpServer.address().port);
}
// PGlite and the old packages keep handles open.
process.exit(0);
