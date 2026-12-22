import { lstatSync, mkdirSync, rmSync } from "node:fs";
import { createConnection, createServer, type Server, Socket } from "node:net";
import { join } from "node:path";
import { setTimeout } from "node:timers/promises";

function socketStat(path: string) {
	try {
		const stat = lstatSync(path);
		if (!stat.isSocket()) throw new Error(`Expected a runner socket at ${path}`);
		return stat;
	} catch (error) {
		if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
	}
}

async function ownerIsGone(path: string, signal: AbortSignal): Promise<boolean> {
	signal.throwIfAborted();
	const connection = createConnection({ path, signal });
	try {
		return await new Promise<boolean>((resolve, reject) => {
			connection.once("connect", () => resolve(false));
			connection.on("error", (error: NodeJS.ErrnoException) => {
				if (error.code === "ENOENT" || error.code === "ECONNREFUSED") resolve(true);
				else reject(error);
			});
		});
	} finally {
		connection.destroy();
	}
}

export function watchNativeParent(fd: string, stop: (reason: string) => void): Socket {
	if (fd !== "3") throw new Error("HYPERIDLE_PARENT_FD must be 3");
	let pipe: Socket;
	try {
		pipe = new Socket({ fd: 3, readable: true, writable: false });
	} catch (error) {
		throw new Error(
			`HYPERIDLE_PARENT_FD=3 is not an open parent pipe: ${error instanceof Error ? error.message : String(error)}`,
		);
	}
	for (const event of ["end", "error", "close"] as const) {
		pipe.once(event, () => stop(`parent ${event}`));
	}
	pipe.resume();
	return pipe;
}

export async function claimRunnerSocket(
	dataDir: string,
	signal: AbortSignal,
	programs?: () => Record<string, string>,
): Promise<Server> {
	const path = join(dataDir, "runner.sock");
	// libuv truncates overlong Unix socket paths on macOS.
	if (Buffer.byteLength(path) > 103) throw new Error(`Runner socket path is too long: ${path}`);
	mkdirSync(dataDir, { recursive: true, mode: 0o700 });
	while (!signal.aborted) {
		const server = createServer((connection) => {
			connection.on("error", () => undefined);
			if (!programs) {
				connection.destroy();
				return;
			}
			try {
				connection.end(JSON.stringify(programs()), () => connection.destroy());
			} catch {
				connection.destroy();
			}
		});
		try {
			await new Promise<void>((resolve, reject) => {
				server.once("error", reject);
				server.listen(path, () => {
					server.off("error", reject);
					resolve();
				});
			});
			if (signal.aborted) {
				await new Promise<void>((resolve) => server.close(() => resolve()));
				signal.throwIfAborted();
			}
			return server;
		} catch (error) {
			if ((error as NodeJS.ErrnoException).code !== "EADDRINUSE") throw error;
		}
		// The profile host admits one replacement. Recheck in case the old runner closed.
		const previous = socketStat(path);
		if (!previous) continue;
		if (await ownerIsGone(path, signal)) {
			const current = socketStat(path);
			if (current?.ino === previous.ino && current.dev === previous.dev) {
				rmSync(path, { force: true });
				continue;
			}
		}
		await setTimeout(100, undefined, { signal });
	}
	throw signal.reason;
}
