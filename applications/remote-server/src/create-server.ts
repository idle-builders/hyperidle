// @lore: Hono notFound — two layers mount on same /api router; parent notFound fires, not sub-app's; composeApiApplication builds the canonical 404 on root app

import { createRequire } from "node:module";
import * as path from "node:path";
import { type ServerType, serve, upgradeWebSocket } from "@hono/node-server";
import {
	applyFactoryCoreState,
	composeApiApplication,
	health,
	installedPluginsDir,
	registerCoreDomainServices,
} from "@hyperidle/core-api";
import { bootCoreApi, type CoreApiBoot } from "@hyperidle/core-api/boot";
import { createJoinRoutes, type SignIn } from "@hyperidle/core-api/join";
import {
	resolvePglitePath,
	serverDisposer,
	serverFetch,
	waitForListening,
} from "@hyperidle/core-api/server";
import {
	createPgliteDb,
	createPostgresDb,
	type DbHandle,
	type HyperIdleDb,
	type PgliteDbHandle,
	startDatabaseBackups,
} from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { WebSocketServer } from "ws";
import { resolveProfile } from "./profiles.js";

// @lore: npm workspace scripts set npm_package_version to the workspace version. The root package owns the release version.
const localRequire = createRequire(import.meta.url);
const SERVER_VERSION: string =
	(localRequire("../../../package.json") as { version?: string }).version ?? "";

export interface CreateServerDeps {
	readonly db?: HyperIdleDb;
	/**
	 * Interface to bind the listening socket to. Omitted → `@hono/node-server`
	 * binds EVERY interface, which is what the hosted deployment needs (the
	 * container must be reachable from its ingress).
	 */
	readonly hostname?: string;
	/**
	 * The plugins that ship with the server, one folder each. Omitted →
	 * `HYPERIDLE_BUNDLED_PLUGINS_DIR`, else the repo's own `plugins/` (the
	 * server image carries the repo, so it is there too).
	 */
	readonly bundledPluginsDir?: string;
	/** Where people sign in to join this server. Omitted → nobody can join. */
	readonly signIn?: SignIn;
}

export interface ServerHandle {
	readonly httpServer: ServerType;
	readonly dispose: () => Promise<void>;
	/** Call any registered action in-process as a specific actor — for multi-actor integration test scenarios. */
	readonly callActionAs: NonNullable<CoreApiBoot["callActionAs"]>;
	/** Mint a WebSocket upgrade token for a specific actor — for integration tests that connect as non-default users. */
	readonly mintWsTokenFor: NonNullable<CoreApiBoot["mintWsTokenFor"]>;
}

function resolveBundledPluginsDir(deps: CreateServerDeps): string {
	return (
		deps.bundledPluginsDir ??
		process.env.HYPERIDLE_BUNDLED_PLUGINS_DIR ??
		path.resolve(path.dirname(new URL(import.meta.url).pathname), "../../..", "plugins")
	);
}

export async function createServer(port: number, deps: CreateServerDeps): Promise<ServerHandle> {
	let dbHandle: DbHandle | null = null;
	let pgliteHandle: PgliteDbHandle | null = null;
	let dbPath: string | undefined;
	let db: HyperIdleDb;
	let pluginsBaseDir: string | undefined;
	const profile = resolveProfile(process.env);
	if (deps.db) {
		db = deps.db;
	} else {
		const rawDbUrl = process.env.DATABASE_URL ?? profile.dbUrlDefault;
		const dbUrl = profile.dbDriver === "pglite" ? resolvePglitePath(rawDbUrl) : rawDbUrl;
		if (profile.dbDriver === "pglite") {
			pgliteHandle = await createPgliteDb(dbUrl);
			dbHandle = pgliteHandle;
			dbPath = dbUrl;
		} else {
			dbHandle = createPostgresDb(dbUrl);
		}
		db = dbHandle.db;
		pluginsBaseDir = installedPluginsDir(dbUrl);
	}

	// @lore: factory bootstrap — applyFactoryCoreState inserts system:propagation actor; idempotent; must run before any write
	await applyFactoryCoreState(db);

	const eventBus = new EventBus();

	const hasSecret = Boolean(process.env.HYPERIDLE_CREDENTIAL_KEY ?? process.env.HYPERIDLE_API_KEY);
	if (!hasSecret) {
		// biome-ignore lint/suspicious/noConsole: intentional boot-time warning before observability adapter is constructed
		console.warn(
			"[HyperIdle] No HYPERIDLE_CREDENTIAL_KEY/HYPERIDLE_API_KEY set — connection token writes will be refused (MISSING_ROOT_SECRET) until a secret is configured.",
		);
	}

	const coreApi = await bootCoreApi({
		db,
		eventBus,
		upgradeWebSocket,
		...(pluginsBaseDir ? { pluginsBaseDir } : {}),
		bundledPluginsDir: resolveBundledPluginsDir(deps),
		sharedServer: profile.profile !== "laptop",
		...(deps.signIn ? { joinRoutes: createJoinRoutes.bind(null, deps.signIn) } : {}),
		serviceBootstrap: (ctx) => registerCoreDomainServices(ctx),
		serverVersion: SERVER_VERSION,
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
		port,
		...(deps.hostname === undefined ? {} : { hostname: deps.hostname }),
		websocket: { server: wss },
	});
	await waitForListening(httpServer);
	const stopBackups =
		pgliteHandle && dbPath
			? startDatabaseBackups(dbPath, pgliteHandle.runExclusive, (err) => {
					process.stderr.write(`[remote-server] Database backup failed: ${err}\n`);
				})
			: undefined;

	const dispose = serverDisposer({
		requests,
		app,
		coreApi,
		wss,
		httpServer,
		stopBackups,
		dbHandle,
	});
	if (!coreApi.callActionAs)
		throw new Error("callActionAs not available — server was built without db");
	if (!coreApi.mintWsTokenFor)
		throw new Error("mintWsTokenFor not available — server was built without WS support");
	return {
		httpServer,
		dispose,
		callActionAs: coreApi.callActionAs,
		mintWsTokenFor: coreApi.mintWsTokenFor,
	};
}
