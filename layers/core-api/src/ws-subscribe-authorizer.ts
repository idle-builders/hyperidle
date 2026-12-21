import type { HyperIdleDb } from "@hyperidle/db";
import { canReadDocument, canReadThread, type HostKind } from "@hyperidle/domain-model";
import type { SubscribeAuthorizer } from "./ws-connection-hub.js";

interface RealtimeThreadRow {
	readonly hostKind: string;
	readonly hostId: string;
	readonly deletedAt: string | null;
	readonly participants: string;
}

/** Port for `conversation`'s thread read. */
interface RealtimeThreadReader {
	getThreadById(db: HyperIdleDb, id: string): Promise<RealtimeThreadRow | undefined>;
}

/** Structural mirror of `@hyperidle/document`'s `DocumentRow`, narrowed to
 * what `canReadDocument` needs. */
interface RealtimeDocumentRow {
	readonly parentKind: string | null;
	readonly scopeKind: string;
	readonly scopeId: string | null;
	readonly slot: string;
}

/** Port for `document`'s subscribe-time visibility read. */
interface RealtimeDocumentReader {
	getForSubscribe(db: HyperIdleDb, id: string): Promise<RealtimeDocumentRow | undefined>;
}

/** Port for subject resolution — the actor plus every agent they own. */
interface RealtimeUserReader {
	listOwnedBy(db: HyperIdleDb, ownerId: string): Promise<readonly { readonly id: string }[]>;
}

// ---------------------------------------------------------------------------
export interface SubscribeAuthorizerDeps {
	readonly conversation: RealtimeThreadReader;
	readonly document: RealtimeDocumentReader;
	readonly users: RealtimeUserReader;
}

/**
 * Build an authorizer:
 *  - global topics (`conversations`, `documents`, `tasks`, `users`): any authenticated identity
 *  - `thread:<id>`: exactly who `canReadThread` admits, including the document host ACL
 *  - `document:<id>`: exactly who `canReadDocument`/`open_document` would admit
 *  - everything else: denied
 */
export function createDbSubscribeAuthorizer(
	db: HyperIdleDb,
	deps: SubscribeAuthorizerDeps,
): SubscribeAuthorizer {
	// @lore: tasks and sessions:running are global (any signed-in identity) — no per-row ACL; task:<id> likewise admits any authenticated identity
	const GLOBAL_TOPICS = new Set([
		"conversations",
		"documents",
		"tasks",
		"users",
		"sessions:running",
	]);
	async function senderInThread(senderId: string, threadId: string): Promise<boolean> {
		const row = await deps.conversation.getThreadById(db, threadId);
		if (!row || row.deletedAt !== null) return false;
		if (row.hostKind === "document") return senderCanReadDocument(senderId, row.hostId);
		try {
			const parts = JSON.parse(row.participants);
			if (!Array.isArray(parts)) return false;
			return canReadThread(senderId, { hostKind: row.hostKind as HostKind, members: parts });
		} catch {
			return false;
		}
	}
	/** Same `:subjects` resolution `document-actions.ts`'s `resolveViewer` does — uses `canReadDocument` so the socket and the read can never diverge. */
	async function senderCanReadDocument(senderId: string, documentId: string): Promise<boolean> {
		const row = await deps.document.getForSubscribe(db, documentId);
		if (!row) return false;
		const owned = await deps.users.listOwnedBy(db, senderId);
		return canReadDocument([senderId, ...owned.map((u) => u.id)], row);
	}
	return {
		deliveryCheck(topic, data) {
			if (topic !== "conversations" && !topic.startsWith("task:")) return;
			let change: { object?: string; objectId?: string } | undefined;
			try {
				change = JSON.parse(data)?.data;
			} catch {
				return async () => false;
			}
			if (change?.object !== "thread") return;
			const id = change.objectId;
			let thread: Promise<RealtimeThreadRow | undefined> | undefined;
			return async (sender) => {
				if (!id) return false;
				thread ??= deps.conversation.getThreadById(db, id);
				const row = await thread;
				if (!row) return false;
				return row.hostKind !== "document" || senderCanReadDocument(sender, row.hostId);
			};
		},
		canSubscribe(senderId: string, topic: string): Promise<boolean> {
			if (GLOBAL_TOPICS.has(topic)) return Promise.resolve(true);
			if (topic.startsWith("thread:")) {
				const threadId = topic.slice("thread:".length);
				if (!threadId) return Promise.resolve(false);
				return senderInThread(senderId, threadId);
			}
			if (topic.startsWith("document:")) {
				const documentId = topic.slice("document:".length);
				if (!documentId) return Promise.resolve(false);
				return senderCanReadDocument(senderId, documentId);
			}
			// An inbox nudge — admits only the identity named in the topic itself, no table read.
			if (topic.startsWith("user:")) {
				const userId = topic.slice("user:".length);
				return Promise.resolve(userId.length > 0 && userId === senderId);
			}
			if (topic.startsWith("task:")) {
				const taskId = topic.slice("task:".length);
				return Promise.resolve(Boolean(taskId));
			}
			return Promise.resolve(false);
		},
	};
}
