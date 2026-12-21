import * as net from "node:net";
import { type ServerType, serve, upgradeWebSocket } from "@hono/node-server";
import {
	composeApiApplication,
	health,
	installedPluginsDir,
	registerCoreDomainServices,
} from "@hyperidle/core-api";
import { bootCoreApi } from "@hyperidle/core-api/boot";
import {
	resolvePglitePath,
	serverDisposer,
	serverFetch,
	waitForListening,
} from "@hyperidle/core-api/server";
import { createPgliteDb, type HyperIdleDb, startDatabaseBackups } from "@hyperidle/db";
import { EventBus } from "@hyperidle/event-bus";
import { WebSocketServer } from "ws";
// @lore: ws — ships no type declarations; @types/ws must be in devDependencies alongside ws; stale local dist masks missing @types on a clean npm ci

export interface CreateServerDeps {
	readonly db?: HyperIdleDb;
	readonly hostname?: string;
	/**
	 * The plugins that ship inside the app, one folder each. Omitted →
	 * `HYPERIDLE_BUNDLED_PLUGINS_DIR`, which `main.ts` sets (the packaged app's
	 * `Resources/plugins`, or the repo's `plugins/` in development). This file
	 * is bundled into `main.cjs`, so it cannot find the folder from its own path.
	 */
	readonly bundledPluginsDir?: string;
	/** Version reported on /api/health (falls back to npm_package_version). Pass app.getVersion() in Electron. */
	readonly serverVersion?: string;
}

export interface ServerHandle {
	readonly httpServer: ServerType;
	readonly dispose: () => Promise<void>;
}

/**
 * Resolve a concrete OS-assigned loopback port by briefly binding `:0`, reading
 * the assigned port, then releasing it. Used so the server URL is known before
 * `serve()` binds — callers that need the port for runner bootstrapping read it
 * after `createServer` resolves.
 */
async function resolveFreeLoopbackPort(hostname: string | undefined): Promise<number> {
	return await new Promise<number>((resolve, reject) => {
		const probe = net.createServer();
		probe.once("error", reject);
		probe.listen(0, hostname ?? "127.0.0.1", () => {
			const address = probe.address();
			const resolvedPort = typeof address === "object" && address !== null ? address.port : 0;
			probe.close((closeErr) => (closeErr ? reject(closeErr) : resolve(resolvedPort)));
		});
	});
}

export async function createServer(port: number, deps: CreateServerDeps): Promise<ServerHandle> {
	let dbHandle: Awaited<ReturnType<typeof createPgliteDb>> | null = null;
	let dbPath: string | undefined;
	let db: HyperIdleDb;
	let pluginsBaseDir: string | undefined;
	if (deps.db) {
		db = deps.db;
	} else {
		const rawDbUrl = process.env.DATABASE_URL ?? "./hyperidle-pg";
		const dbUrl = resolvePglitePath(rawDbUrl);
		dbHandle = await createPgliteDb(dbUrl);
		db = dbHandle.db;
		dbPath = dbUrl;
		pluginsBaseDir = installedPluginsDir(dbUrl);
	}
	const bundledPluginsDir = deps.bundledPluginsDir ?? process.env.HYPERIDLE_BUNDLED_PLUGINS_DIR;
	const eventBus = new EventBus();

	const hasSecret = Boolean(process.env.HYPERIDLE_CREDENTIAL_KEY ?? process.env.HYPERIDLE_API_KEY);
	if (!hasSecret) {
		// biome-ignore lint/suspicious/noConsole: intentional boot-time warning before observability adapter is constructed
		console.warn(
			"[HyperIdle] No HYPERIDLE_CREDENTIAL_KEY/HYPERIDLE_API_KEY set — connection token writes will be refused (MISSING_ROOT_SECRET) until a secret is configured.",
		);
	}

	const listenPort = port === 0 ? await resolveFreeLoopbackPort(deps.hostname) : port;

	const coreApi = await bootCoreApi({
		db,
		eventBus,
		upgradeWebSocket,
		...(pluginsBaseDir ? { pluginsBaseDir } : {}),
		...(bundledPluginsDir ? { bundledPluginsDir } : {}),
		serviceBootstrap: (ctx) => registerCoreDomainServices(ctx),
		...(deps.serverVersion ? { serverVersion: deps.serverVersion } : {}),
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
		port: listenPort,
		...(deps.hostname === undefined ? {} : { hostname: deps.hostname }),
		websocket: { server: wss },
	});
	await waitForListening(httpServer);
	const stopBackups =
		dbHandle && dbPath
			? startDatabaseBackups(dbPath, dbHandle.runExclusive, (err) => {
					process.stderr.write(`[desktop] Database backup failed: ${err}\n`);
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
	return { httpServer, dispose };
}
