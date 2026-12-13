import { inspect } from "node:util";
import { createLogger } from "@hyperidle/diagnostics";
import { createServer } from "./create-server.js";
import { validateStartupEnv } from "./validate-startup-env.js";

const log = createLogger({ pkg: "remote-server" });

let dispose: (() => Promise<void>) | undefined;
let shutdownPromise: Promise<void> | undefined;
const shutdown = (): Promise<void> => {
	shutdownPromise ??= Promise.resolve()
		.then(() => dispose?.())
		.catch((error: unknown) => {
			log.error("remote-server shutdown failed", {
				error: inspect(error, { customInspect: false }),
			});
			process.exitCode = 1;
		});
	return shutdownPromise;
};

let crashing = false;
process.on("unhandledRejection", (reason: unknown): void => {
	if (crashing) return;
	crashing = true;
	process.exitCode = 1;
	log.error("unhandled rejection", { reason: inspect(reason, { customInspect: false }) });

	const deadline = setTimeout(() => process.exit(1), 5_000);
	void shutdown().then(() => {
		process.stderr.write("", () => {
			clearTimeout(deadline);
			process.exit(1);
		});
	});
});

async function start(): Promise<void> {
	const envError = validateStartupEnv(process.env);
	if (envError) {
		process.stderr.write(`FATAL: ${envError}\n`);
		process.exitCode = 1;
		return;
	}

	const port = Number(process.env.PORT) || 3001;
	const issuer = process.env.HYPERIDLE_SIGN_IN_ISSUER;
	const clientId = process.env.HYPERIDLE_SIGN_IN_CLIENT_ID;
	const handle = await createServer(port, {
		...(issuer && clientId ? { signIn: { issuer, clientId } } : {}),
	});
	dispose = handle.dispose;
	log.info(`remote-server running on http://localhost:${port}`);
	process.once("SIGINT", () => void shutdown());
	process.once("SIGTERM", () => void shutdown());
}

void start();
