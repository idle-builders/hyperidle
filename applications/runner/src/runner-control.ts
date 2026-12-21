import type { Logger } from "@hyperidle/diagnostics";
import type { RunnerHandle } from "./index.js";

interface ParentPort {
	on(event: "message", listener: (event: { data: unknown }) => Promise<void>): void;
	postMessage(msg: unknown): void;
}

// @lore: process.parentPort — injected by Electron utility process runtime; absent in CLI; not in @types/node.
const parentPort = (process as { parentPort?: ParentPort }).parentPort;

export const notifyDesktop = parentPort
	? (text: string) => parentPort.postMessage({ type: "notice", text })
	: undefined;

export function connectRunnerControl(
	runner: Pick<RunnerHandle, "takeAgent" | "heldAgentIds" | "movedAwayAgentIds">,
	logger: Pick<Logger, "error">,
	shutdown: (signal: string) => void,
	port: ParentPort | undefined = parentPort,
): (signal: string) => void {
	let stopping = false;
	function stop(signal: string): void {
		if (stopping) return;
		stopping = true;
		shutdown(signal);
	}

	port?.on("message", async ({ data }) => {
		if (stopping || !data || typeof data !== "object" || !("type" in data)) return;
		if (data.type === "shutdown") return stop("desktop");
		if (data.type !== "take" && data.type !== "state") return;
		if (!("agentId" in data) || typeof data.agentId !== "string") return;
		const { agentId } = data;
		if (data.type === "take") {
			try {
				await runner.takeAgent(agentId);
			} catch (err) {
				logger.error("runner.takeAgent failed", { agentId, error: String(err) });
			}
		}
		if (stopping || !("reqId" in data) || typeof data.reqId !== "string") return;
		if (data.type === "take" && !data.reqId) return;
		port.postMessage({
			type: "state",
			reqId: data.reqId,
			held: runner.heldAgentIds().includes(agentId),
			movedAway: runner.movedAwayAgentIds().includes(agentId),
		});
	});
	return stop;
}
