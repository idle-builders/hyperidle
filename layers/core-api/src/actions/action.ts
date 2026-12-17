import type { HyperIdleDb } from "@hyperidle/db";
import type {
	ActionDeclaration,
	ActionResult,
	DocumentRow,
	SearchDocumentsInput,
} from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";

// ActionContext carries db alongside actor/eventBus/now.
// @lore: `caller` comes only from an agent key's run header (auth middleware); no action reads it for authorization — the task or thread is checked, not the run
export interface ActionContext {
	readonly actor: string;
	readonly db: HyperIdleDb;
	readonly eventBus: EventBus;
	readonly now: string;
	readonly caller?: {
		readonly sessionId: string;
		readonly taskId: string | null;
		readonly threadId: string | null;
	};
	// @lore: `true` only for system-initiated calls; gates edit_document's forbidden_parent_kind invariant (agent/workflow parents are system-only)
	readonly internal?: boolean;
	/** A participant authorizing the new run's thread membership during workflow approval. */
	readonly workflowRunAuthorizer?: string;
}

// Structural, not nominal — nested Services declare local mirrors (may not import the layer's own package).
export interface Action<I = unknown, O = unknown> {
	readonly declaration: ActionDeclaration<I, O>;
	readonly run: (ctx: ActionContext, input: I) => Promise<ActionResult<O>>;
}

/** search_documents's bound run — the only door a document-reading neighbour gets onto @hyperidle/document. */
export type SearchDocumentsRunFn = (
	ctx: ActionContext,
	input: SearchDocumentsInput,
) => Promise<ActionResult<DocumentRow[]>>;
