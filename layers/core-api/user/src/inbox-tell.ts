import { randomUUID } from "node:crypto";
import type { HyperIdleDb, WriteExecutor } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import type { InboxReason } from "@hyperidle/domain-model";
import { insertInboxRow } from "./follows-store.js";

/** One reason for a user to look at something. `key` makes the same wake one row. */
export interface InboxTell {
	readonly userId: string;
	readonly reason: InboxReason;
	readonly key: string;
	readonly changeId?: string;
	readonly followId?: string;
	readonly objectId?: string;
}

/** The WS nudge on `user:<id>`. Absent → no push (no WS wired). */
export type InboxNudge = (topic: string, envelope: unknown) => void;

const logger = createLogger({ pkg: "user.inbox-tell" });

/** Insert the durable wake and return a nudge to run after the write commits. */
export async function stageInboxTell(
	db: WriteExecutor,
	tell: InboxTell,
	now: string,
	nudge?: InboxNudge,
): Promise<(() => void) | undefined> {
	const inserted = await insertInboxRow(db, {
		id: randomUUID(),
		userId: tell.userId,
		reason: tell.reason,
		key: tell.key,
		changeId: tell.changeId ?? null,
		followId: tell.followId ?? null,
		objectId: tell.objectId ?? null,
		createdAt: now,
		seenAt: null,
		readAt: null,
	});
	if (!(inserted && nudge)) return undefined;
	const topic = `user:${tell.userId}`;
	return () => {
		try {
			nudge(topic, { type: "update", topic, kind: "inbox", data: { id: inserted.id } });
		} catch (error) {
			logger.error("inbox nudge failed", { userId: tell.userId, error: String(error) });
		}
	};
}

/** Write and nudge immediately on a top-level database connection. */
export async function tellUser(
	db: HyperIdleDb,
	tell: InboxTell,
	now: string,
	nudge?: InboxNudge,
): Promise<void> {
	(await stageInboxTell(db, tell, now, nudge))?.();
}
