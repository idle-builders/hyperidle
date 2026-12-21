export { EventBus } from "./event-bus.js";
export type {
	AgentRunAdmissionFailedEvent,
	AgentRunAdmissionFailureCode,
	AgentRunLifecycleChangedEvent,
	ChangesRow,
	DomainEvent,
	EventByType,
	EventHandler,
	EventType,
	ObjectChangeEvent,
	PropagationAppliedEvent,
	PropagationFailedEvent,
	RunFailedPermanentlyEvent,
	SandboxWritebackChange,
	SandboxWritebackChangesDetectedEvent,
	SessionEndedEvent,
	SessionNotReturnedEvent,
	SessionRequestQueuedEvent,
	SessionStartedEvent,
	ToolCallRecordedEvent,
	WildcardHandler,
	WildcardType,
} from "./events.js";
export { EVENT_TYPES, objectEvent } from "./events.js";

// Callers detach their own listeners before draining and handle errors at the source.
export class PendingWork {
	private readonly pending = new Set<Promise<unknown>>();
	track(work: Promise<unknown>): void {
		this.pending.add(work);
		const drop = () => this.pending.delete(work);
		void work.then(drop, drop);
	}
	async drain(): Promise<void> {
		while (this.pending.size) await Promise.allSettled(this.pending);
	}
}
