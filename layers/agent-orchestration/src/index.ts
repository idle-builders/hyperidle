/** The agents' runner on this computer: their keys, their inboxes, and their tools through the door. */

export { createGitRunner } from "./git-runner.js";
export { type ActionToolDeclaration, actionToolsThroughDoor } from "./runner/action-tools.js";
export {
	type AgentRunner,
	type AgentRunnerDeps,
	createAgentRunner,
} from "./runner/agent-runner.js";
export {
	type CoreDoor,
	type CoreFetch,
	createCoreDoor,
	type DoorResult,
} from "./runner/core-door.js";
/** Exposed for callers with no HTTP composition root (e.g. `tools/eval`'s `runEvalSession`). */
export type {
	ProvisionSessionDeps,
	RunOrchestrationComposition,
	RunOrchestrationHarnessRuntimeAdapter,
	RunOrchestrationReturnStatusToolAdapter,
	SessionReportInput,
} from "./services/run-orchestration-composition.js";
export { buildRunOrchestrationComposition } from "./services/run-orchestration-composition.js";
export {
	computeNextRetryAt,
	deletePendingReport,
	loadDuePendingReports,
	type PendingReportRow,
	persistPendingReport,
	recordPendingReportFailure,
} from "./pending-report-relay.js";
