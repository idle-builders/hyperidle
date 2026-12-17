import { EventBus } from "@hyperidle/event-bus";
import type { RunnerDb } from "@hyperidle/runner-db";
import { describe, expect, test, vi } from "vitest";
import { runSession } from "../runtime.js";
import { buildTestPorts } from "./test-ports.js";

describe("runSession modes", () => {
	test("assemble returns context without claim, admission, or harness side effects", async () => {
		const ports = buildTestPorts();
		const claim = vi.spyOn(ports.sessionRequests, "claimSessionRequest");
		const contextPorts: import("../contracts.js").RuntimeDeps["composition"]["context"] = {
			filesystems: { startWatcher: vi.fn(() => ({ stop: vi.fn() })) },
		};
		const assembleInput: Extract<
			import("../contracts.js").RunOptions,
			{ mode: "assemble" }
		>["input"] = {
			sandboxPath: "/tmp/assemble-mode",
			sessionId: "assemble-1",
			taskId: null,
			agentId: "agent-1",
			teamId: null,
			taskFree: false,
			sourceKind: null,
			sourceId: null,
			sourceCorrelation: null,
		};
		const result = await runSession(
			{
				db: {} as RunnerDb,
				eventBus: new EventBus(),
				ports,
				composition: { context: contextPorts },
			},
			{ mode: "assemble", input: assembleInput },
		);

		expect(result).toMatchObject({ mode: "assembled", context: { itemCount: 0 } });
		expect(claim).not.toHaveBeenCalled();
		expect(ports.sessionProvisioner!.admitSession).not.toHaveBeenCalled();
		expect(ports.sessionProvisioner!.runSession).not.toHaveBeenCalled();
	});
});
