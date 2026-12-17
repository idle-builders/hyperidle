/**
 * RuntimePorts builder for run-orchestration unit tests.
 * sessionRequests and sessionLifecycle wire to real implementations so
 * durable-write assertions mean something; sessionProvisioner is vi.fn().
 */
import type { AgentSessionRequest } from "@hyperidle/runner-db";
import {
	claimSessionRequest,
	findSessionRequest,
	listSessionRequests,
	releaseClaim,
	renewClaim,
	transitionSessionRequest,
} from "@hyperidle/session-requests";
import { vi } from "vitest";
import type { RuntimePorts } from "../contracts.js";
import { transitionRun } from "../transition-run.js";

type RunOrchestrationSessionLifecycleRuntime = RuntimePorts["sessionLifecycle"];

const realSessionLifecyclePort: RunOrchestrationSessionLifecycleRuntime = {
	requestAgentTermination: vi.fn(async () => "accepted" as const),
	recoverRequestedTerminations: vi.fn(async () => 0),
	async transitionAgentRunLifecycle(db, eventBus, input) {
		await transitionRun(
			{
				db,
				eventBus,
				ports: {
					sessionRequests: {
						findSessionRequest,
						listSessionRequests,
						transitionSessionRequest: async (exec, transition) =>
							(await transitionSessionRequest(exec, transition)) as AgentSessionRequest | null,
						// The live-runtime registry ops (`stopSessionRun`/registration) —
						// `transitionAgentRunLifecycle` never calls these; only the
						// terminalize path above does.
						abortSessionRun: () => {
							throw new Error("abortSessionRun: not exercised by transitionAgentRunLifecycle");
						},
						registerSessionRun: () => undefined,
						deregisterSessionRun: () => undefined,
					},
				},
			},
			{
				target: "request",
				intent: "terminalize",
				requestId: input.requestId,
				state: input.state,
				sessionId: input.sessionId,
				claimToken: input.claimToken,
				failureCode: input.failureCode,
				errorMessage: input.errorMessage,
			},
		);
	},
	crashSession: vi.fn(async () => false),
};

export function buildTestPorts(): RuntimePorts {
	return {
		sessionRequests: {
			claimSessionRequest,
			findSessionRequest,
			listSessionRequests,
			releaseClaim,
			renewClaim,
			transitionSessionRequest: async (exec, transition) => {
				return await transitionSessionRequest(exec, transition);
			},
			abortSessionRun: vi.fn(async () => false),
			requeueRun: vi.fn(async (_db, original) => original),
		},
		sessionLifecycle: realSessionLifecyclePort,
		sessionProvisioner: {
			admitSession: vi.fn(),
			runSession: vi.fn(),
		},
	};
}
