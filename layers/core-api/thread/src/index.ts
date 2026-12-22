/**
 * Barrel for @hyperidle/thread (core-api Layer, SQL-owning Service).
 * Typed functions only — must NOT re-export raw `threads`/`messages` pgTable objects (table ownership).
 */

export { listRequests } from "./requests.js";
export {
	type AgentInboxTell,
	addRunToThread,
	createThreadActions,
	readableThreadRows,
	readMessage,
	readThreadWindow,
	type ThreadActionsDeps,
} from "./thread-actions.js";
export type {
	MessageFilter,
	ThreadFilter,
} from "./thread-service.js";
export {
	appSearchPattern,
	canRelayHuddleSignal,
	endLiveHuddles,
	findLiveHuddlesForPerson,
	findThread,
	firstConversationSearchTexts,
	listMessages,
	listThreads,
	matchingDisplayText,
	searchParticipantContent,
} from "./thread-service.js";
