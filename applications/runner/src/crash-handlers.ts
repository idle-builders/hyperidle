import { inspect } from "node:util";
import type { Logger } from "@hyperidle/diagnostics";

/** Returns a process.on("uncaughtException") handler that logs and exits. */
export function makeUncaughtExceptionHandler(logger: Logger): (err: Error) => void {
	return (err: Error): void => {
		logger.error("uncaught exception", { error: err.message, stack: err.stack ?? "(no stack)" });
		exitAfterLogging();
	};
}

/** Returns a process.on("unhandledRejection") handler that logs and exits. */
export function makeUnhandledRejectionHandler(logger: Logger): (reason: unknown) => void {
	return (reason: unknown): void => {
		logger.error("unhandled rejection", {
			reason: typeof reason === "string" ? reason : inspect(reason, { customInspect: false }),
		});
		exitAfterLogging();
	};
}

function exitAfterLogging(): void {
	// Console output can be asynchronous when Electron pipes the runner's stderr.
	const deadline = setTimeout(() => process.exit(1), 1_000);
	process.stderr.write("", "utf8", () => {
		clearTimeout(deadline);
		process.exit(1);
	});
}
