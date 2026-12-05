/**
 * Local structural mirror of `layers/core-api/src/actions/action.ts`'s
 * ActionContext / Action. Services may not import the layer package directly
 * (@hyperidle/core-api), so this declares the identical shape; TypeScript's
 * structural typing makes the return value assignable at the composition root.
 */

import type { HyperIdleDb } from "@hyperidle/db";
import type { ActionDeclaration, ActionResult } from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";

export interface ActionContext {
	readonly actor: string;
	readonly db: HyperIdleDb;
	readonly eventBus: EventBus;
	readonly now: string;
	readonly internal?: boolean;
}

export interface Action<I = unknown, O = unknown> {
	readonly declaration: ActionDeclaration<I, O>;
	readonly run: (ctx: ActionContext, input: I) => Promise<ActionResult<O>>;
}
