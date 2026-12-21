import { versionFits } from "@hyperidle/domain-model";
import { createServer as _createServer, type ServerHandle } from "./create-server.js";

export type { ServerHandle };

// @lore: desktop server — must bind 127.0.0.1; omitting hostname listens on all interfaces and exposes the desktop API to the network
const LOOPBACK = "127.0.0.1";

/** Port 0 picks a free port; dev passes 3001 because the web dev server proxies the API there. */
export function startServer(port = 0, serverVersion?: string): Promise<ServerHandle> {
	return _createServer(port, {
		hostname: LOOPBACK,
		...(serverVersion ? { serverVersion } : {}),
	});
}

export function getPort(handle: ServerHandle): number {
	const addr = handle.httpServer.address();
	if (typeof addr === "object" && addr !== null) {
		return addr.port;
	}
	throw new Error("Server not listening on a port");
}

export function waitForHealth(port: number, timeoutMs = 30_000): Promise<void> {
	return waitForServerHealth(`http://${LOOPBACK}:${port}`, timeoutMs, false);
}

export function waitForRemoteHealth(
	serverUrl: string,
	timeoutMs = 30_000,
	clientVersion?: string,
): Promise<void> {
	return waitForServerHealth(serverUrl, timeoutMs, true, clientVersion);
}

async function waitForServerHealth(
	serverUrl: string,
	timeoutMs: number,
	remote: boolean,
	clientVersion?: string,
): Promise<void> {
	const url = `${serverUrl.replace(/\/$/, "")}/api/health`;
	const deadline = Date.now() + timeoutMs;

	while (Date.now() < deadline) {
		try {
			const response = await fetch(url);
			if (response.ok) {
				if (clientVersion) {
					const body = (await response.json()) as { version?: string };
					if (body.version && !versionFits(clientVersion, body.version)) {
						throw new Error(
							`Please update HyperIdle to work with this server. (desktop: ${clientVersion}, server: ${body.version})`,
						);
					}
				}
				return;
			}
		} catch (err) {
			// Re-throw version mismatch immediately — no retry.
			if (remote && err instanceof Error && err.message.startsWith("Please update")) throw err;
			// Server not ready yet; retry after a short delay.
		}
		if (Date.now() + 100 < deadline) {
			await new Promise<void>((resolve) => setTimeout(resolve, 100));
		} else {
			break;
		}
	}

	throw new Error(
		`${remote ? "Remote health" : "Health"} check failed: server at ${url} did not respond within ${timeoutMs}ms`,
	);
}
