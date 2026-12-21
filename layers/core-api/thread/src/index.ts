/**
 * Barrel for @hyperidle/thread (core-api Layer, SQL-owning Service).
 * Typed functions only — must NOT re-export raw `threads`/`messages` pgTable objects (table ownership).
 */

export {
	type AgentInboxTell,
	addRunToThread,
	createThreadActions,
	type ThreadActionsDeps,
} from "./thread-actions.js";
export type {
	MessageFilter,
	ThreadFilter,
	ThreadSearchRow,
} from "./thread-service.js";
export {
	canRelayHuddleSignal,
	endLiveHuddles,
	findLiveHuddlesForPerson,
	findThread,
	firstConversationSearchTexts,
	listMessages,
	listThreads,
	searchConversations,
	searchParticipantContent,
} from "./thread-service.js";
