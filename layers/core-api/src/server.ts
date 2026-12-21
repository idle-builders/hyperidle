import { once } from "node:events";
import * as fs from "node:fs";
import type { Server } from "node:net";
import * as path from "node:path";
import { PendingWork } from "@hyperidle/event-bus";
import type { Hono } from "hono";
import { disposeApp, registerAppDisposers } from "./app.js";
import type { CoreApiBoot } from "./boot.js";

const MIME_TYPES: Record<string, string> = {
	".html": "text/html",
	".js": "application/javascript",
	".css": "text/css",
	".json": "application/json",
	".png": "image/png",
	".jpg": "image/jpeg",
	".svg": "image/svg+xml",
	".ico": "image/x-icon",
	".woff2": "font/woff2",
	".woff": "font/woff",
};

function createStaticHandler(
	dir: string,
	appFetch: (req: Request, env?: unknown) => Response | Promise<Response>,
): (req: Request, env?: unknown) => Response | Promise<Response> {
	const indexPath = path.join(dir, "index.html");

	return (req: Request, env?: unknown): Response | Promise<Response> => {
		const url = new URL(req.url);
		if (url.pathname.startsWith("/api")) {
			return appFetch(req, env);
		}
		const filePath = path.join(dir, url.pathname);
		if (fs.existsSync(filePath) && fs.statSync(filePath).isFile()) {
			const ext = path.extname(filePath);
			return new Response(fs.readFileSync(filePath), {
				headers: { "Content-Type": MIME_TYPES[ext] ?? "application/octet-stream" },
			});
		}
		return new Response(fs.readFileSync(indexPath), {
			headers: { "Content-Type": "text/html" },
		});
	};
}

// @lore: resolvePglitePath — CWD differs between npm run dev and direct Node; resolve relative paths against repo root, not process.cwd()
export function resolvePglitePath(rawPath: string): string {
	if (rawPath === ":memory:" || path.isAbsolute(rawPath)) {
		return rawPath;
	}
	const repoRoot = path.resolve(path.dirname(new URL(import.meta.url).pathname), "../../..");
	return path.resolve(repoRoot, rawPath);
}

export function serverFetch(
	app: Hono,
	coreApi: Pick<CoreApiBoot, "disposers">,
): { fetch: Hono["fetch"]; stop: () => Promise<void> } {
	// Closing a socket doesn't cancel an action already running for that client.
	const pending = new PendingWork();
	let stopped = false;
	registerAppDisposers(app, coreApi.disposers);
	const dir = process.env.HYPERIDLE_STATIC_DIR;
	const serve =
		dir && fs.existsSync(path.resolve(dir, "index.html"))
			? createStaticHandler(path.resolve(dir), app.fetch)
			: app.fetch;
	return {
		stop() {
			stopped = true;
			return pending.drain();
		},
		fetch(request, env) {
			if (stopped) return new Response(null, { status: 503 });
			const result = serve(request, env);
			if (result instanceof Promise) pending.track(result);
			return result;
		},
	};
}

export async function waitForListening(server: Server): Promise<void> {
	// @lore: when hostname resolution is async, address() is null until listening.
	if (!server.listening) await once(server, "listening");
}

export function serverDisposer({
	requests,
	app,
	coreApi,
	wss,
	httpServer,
	stopBackups,
	dbHandle,
}: {
	requests: ReturnType<typeof serverFetch>;
	app: Hono;
	coreApi: CoreApiBoot;
	wss: { clients: Iterable<{ terminate(): void }>; close(): void };
	httpServer: Server;
	stopBackups: (() => Promise<void>) | undefined;
	dbHandle: { close(): Promise<void> } | null;
}): () => Promise<void> {
	async function shutdown(): Promise<void> {
		async function phase(name: string, cleanup: () => void | Promise<void>) {
			try {
				await cleanup();
			} catch (cause) {
				return { phase: name, cause };
			}
		}
		// Stop accepting first. Upgraded sockets must be terminated before close can settle.
		const admitted = requests.stop();
		const http = phase(
			"http",
			() =>
				new Promise<void>((resolve, reject) =>
					httpServer.close((error) => (error ? reject(error) : resolve())),
				),
		);
		const sockets = phase("websocket", coreApi.disposeWebSocket);
		const clients = phase("clients", () => {
			for (const client of wss.clients) client.terminate();
			wss.close();
		});
		const results = await Promise.all([
			http,
			sockets,
			clients,
			stopBackups && phase("backup", stopBackups),
			phase("requests", () => admitted),
		]);
		results.push(await phase("app-domain", () => disposeApp(app)));
		results.push(await phase("deliveries", () => coreApi.wsHub.flush()));
		if (dbHandle) results.push(await phase("owned-db", () => dbHandle.close()));
		const failures = results.filter(Boolean);
		if (failures.length) throw new AggregateError(failures, "Server disposal failed");
	}
	let pending: Promise<void> | undefined;
	return () => (pending ??= shutdown());
}
