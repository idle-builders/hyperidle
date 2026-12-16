/**
 * Barrel for @hyperidle/user (core-api Layer, SQL-owning Service).
 * Typed functions only — must NOT re-export raw `users`/`teams`/`orgEdges` pgTable objects (table ownership).
 * Users, teams and org edges are one Service — a user with its team is one unit of state; parseCron/nextCronMatch live here because the workflow clock (this Service) is their caller.
 */

// -- agent identity --
export type { AgentIdentityDeps, AgentIdentityPort } from "./agent-identity.js";
export { createAgentIdentityPort } from "./agent-identity.js";
// -- cron (used by the workflow clock's schedule trigger) --
export type { CronFields } from "./cron.js";
export { nextCronMatch, parseCron } from "./cron.js";
// -- factory writers (idempotent first-boot actor insert, agent status flip) --
export { insertUserIfAbsent, setAgentsStatus } from "./factory-writers.js";
// -- follow fire (the nine object events wake a person's follows) --
export type {
	FollowFireDeps,
	FollowFireDisposer,
	SearchTasksReachFn,
	SearchThreadsReachFn,
} from "./follow-fire.js";
export { registerFollowFire } from "./follow-fire.js";
// -- follows and inbox (follow search/edit/wake state) --
export type {
	FollowsFilter,
	InboxRowFilter,
} from "./follows-store.js";
export {
	deleteFollow,
	deleteFollows,
	deleteReadInboxRowsBefore,
	getFollow,
	insertFollow,
	insertInboxRow,
	listFollows,
	listInboxRows,
	markInboxRead,
	markInboxSeen,
	setFollowsPaused,
	updateFollow,
} from "./follows-store.js";
// -- inbox rows (a reason for a person or an agent to look) --
export type { InboxNudge, InboxTell } from "./inbox-tell.js";
export { tellUser } from "./inbox-tell.js";
// -- org edges --
export type { UpsertOrgEdgeInput } from "./org-edges.js";
export { deleteOrgEdge, listOrgEdges, upsertOrgEdge } from "./org-edges.js";
// -- runnable-agent invariant (the shared runnable check) --
export type { RunnableAgent } from "./runnable-agent.js";
export { AgentNotRunnableError, isRunnableAgent, requireRunnableAgent } from "./runnable-agent.js";
// -- team lookup --
export type { CreateTeamInput } from "./team-lookup.js";
export { createTeam, getGlobalTeam, getTeam, listTeams } from "./team-lookup.js";
// -- upgrade token store --
export type { UpgradeTokenStore } from "./upgrade-token-store.js";
export { createUpgradeTokenStore } from "./upgrade-token-store.js";
// -- user actions (search_users / open_user / edit_user) --
export type { UserActionsDeps } from "./user-actions.js";
export { createUserActions } from "./user-actions.js";
// -- a person's own key (who a request is) --
export { findPersonByEmail, findUserByKey, giveUserKey, newUserKey } from "./user-key.js";
// -- live updates for people's pages --
export { registerUserLiveUpdates } from "./user-live-updates.js";
// -- user store (single owner of `users` row read/write) --
export type { UserFilter, UserWithTeams } from "./user-store.js";
export {
	findUser,
	getOrCreateUser,
	insertUser,
	listUsers,
	setUserTeams,
	updateUser,
} from "./user-store.js";
// -- workflow actions --
export type { WorkflowActionsDeps } from "./workflow-actions.js";
export { createWorkflowActions } from "./workflow-actions.js";
// -- workflow clock (the schedule half — cron due rows) --
export type {
	WorkflowClock,
	WorkflowClockConfig,
	WorkflowClockDeps,
} from "./workflow-clock.js";
export { startWorkflowClock, tick as tickWorkflowClock } from "./workflow-clock.js";
// -- workflow fire (the nine object events fire a workflow creating a task) --
export type {
	EditTaskFn,
	SearchTasksFireFn,
	WorkflowFireDeps,
	WorkflowFireDisposer,
} from "./workflow-fire.js";
export { registerWorkflowFire } from "./workflow-fire.js";
export type { StepTask, WorkflowStepsDeps } from "./workflow-steps.js";
export { afterVerdict, agentMayDecide, askReviewer, workflowSteps } from "./workflow-steps.js";
// -- workflows store --
export type { WorkflowsFilter } from "./workflows-store.js";
export {
	deleteWorkflow,
	deleteWorkflows,
	getWorkflow,
	insertWorkflow,
	listDueWorkflows,
	listWorkflows,
	setWorkflowsPaused,
	updateWorkflow,
} from "./workflows-store.js";
