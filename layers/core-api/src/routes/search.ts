import type { HyperIdleDb } from "@hyperidle/db";
import type {
	ActionResult,
	ApiErrorResponse,
	DocumentRow,
	SearchDocumentsInput,
} from "@hyperidle/domain-model";
import { API_ERROR_CODES, appSummary, appTitle } from "@hyperidle/domain-model";
import type { HyperIdleEnv } from "@hyperidle/domain-model/http";
import type { EventBus } from "@hyperidle/event-bus";
import * as work from "@hyperidle/task";
import {
	appSearchPattern,
	firstConversationSearchTexts,
	matchingDisplayText,
	searchParticipantContent,
} from "@hyperidle/thread";
import { listTeams } from "@hyperidle/user";
import { Hono } from "hono";
import z from "zod";
import type { ActionContext } from "../actions/action.js";
import { excerpt } from "./excerpt.js";

type SearchDocumentsRunFn = (
	ctx: ActionContext,
	input: SearchDocumentsInput,
) => Promise<ActionResult<DocumentRow[]>>;

/** Max results per category */
const MAX_PER_CATEGORY = 5;

/** One hit in find: what it is, the stretch of its text that matched, and where it lives. */
interface Hit {
	readonly id: string;
	readonly title: string;
	readonly snippet: string;
	/** The team it belongs to, by name; a conversation belongs to no team. */
	readonly team: string | null;
	readonly at: string;
}

/**
 * An app found: a document or a message that is one. `on` is where it opens beside — the
 * conversation or task it was made in; null for one that is a page of its own.
 */
interface AppHit extends Hit {
	readonly kind: "document" | "message";
	readonly on: { readonly kind: "thread" | "task"; readonly id: string } | null;
}

/** The first of `texts` that matches, as its excerpt; empty when only something unshown matched. */
function firstExcerpt(texts: readonly (string | null | undefined)[], query: string): string {
	for (const text of texts) {
		const found = text ? excerpt(text, query) : null;
		if (found) return found;
	}
	return "";
}

/** Quote LIKE metacharacters so a query is a literal substring. */
function likePattern(query: string): string {
	return `%${query.replace(/[\\%_]/g, "\\$&")}%`;
}

export function createSearchRoutes(
	db: HyperIdleDb,
	eventBus: EventBus,
	searchDocuments: SearchDocumentsRunFn,
	readableDocumentIds: import("@hyperidle/thread").ThreadActionsDeps["readableDocumentIds"],
): Hono<HyperIdleEnv> {
	const router = new Hono<HyperIdleEnv>();

	// Cap query length to prevent long full-table LIKE scans.
	const SEARCH_QUERY_SCHEMA = z.string().min(1).max(200);

	router.get("/", async (c) => {
		const userId = c.get("userId");
		const rawQuery = c.req.query("q");

		// Trim before validation so whitespace-only strings fail the min(1) check.
		const parsed = SEARCH_QUERY_SCHEMA.safeParse(rawQuery?.trim());
		if (!parsed.success) {
			const response: ApiErrorResponse = {
				error: "Query parameter 'q' is required (1–200 chars)",
				code: API_ERROR_CODES.VALIDATION_ERROR,
			};
			return c.json(response, 400);
		}

		const query = parsed.data;
		const ctx: ActionContext = { actor: userId, db, eventBus, now: new Date().toISOString() };

		const pattern = likePattern(query);
		const appPattern = appSearchPattern(query);

		const conversations = new Map<string, Hit & { matchedMessageId: string | null }>();
		const appMessageHits: AppHit[] = [];
		// HTML candidates are matched using the same decoded metadata shown in results.
		// Page through candidates so filtered pages cannot push real hits out of the cap.
		const batchSize = MAX_PER_CATEGORY * 10;
		async function visibility(rows: readonly { hostKind: string; hostId: string }[]) {
			const ids = rows.filter((row) => row.hostKind === "document").map((row) => row.hostId);
			const allowed = await readableDocumentIds(db, userId, ids);
			return (row: (typeof rows)[number]) => row.hostKind !== "document" || allowed.has(row.hostId);
		}
		let after: Pick<Hit, "at" | "id"> | undefined;
		let conversationOffset = 0;
		let pendingTitle: (Hit & { matchedMessageId: null }) | null = null;
		const needle = query.toLowerCase();
		while (conversations.size < MAX_PER_CATEGORY) {
			const rows = await searchParticipantContent(
				db,
				userId,
				pattern,
				appPattern,
				"conversation",
				conversationOffset,
				batchSize,
				after,
			);
			const visible = await visibility(rows);
			for (const row of rows) {
				if (pendingTitle && row.id !== pendingTitle.id) {
					conversations.set(pendingTitle.id, pendingTitle);
					pendingTitle = null;
					if (conversations.size === MAX_PER_CATEGORY) break;
				}
				if (!visible(row)) continue;
				if (conversations.has(row.id)) continue;
				const text = matchingDisplayText(row, query);
				const messageSnippet = text === undefined ? null : excerpt(text, query);
				if (messageSnippet) {
					if (pendingTitle?.id === row.id) pendingTitle = null;
					conversations.set(row.id, {
						id: row.id,
						matchedMessageId: row.messageId,
						title: row.title?.trim() ? row.title : "",
						snippet: messageSnippet,
						team: null,
						at: row.lastActiveAt,
					});
					if (conversations.size === MAX_PER_CATEGORY) break;
					continue;
				}
				const titleSnippet = row.title?.toLowerCase().includes(needle)
					? excerpt(row.title, query)
					: null;
				if (!titleSnippet) continue;
				const hit: Hit & { matchedMessageId: null } = {
					id: row.id,
					matchedMessageId: null,
					title: row.title?.trim() ? row.title : "",
					snippet: titleSnippet,
					team: null,
					at: row.lastActiveAt,
				};
				if (row.messageId === null) {
					conversations.set(row.id, hit);
					if (conversations.size === MAX_PER_CATEGORY) break;
				} else {
					pendingTitle ??= hit;
				}
			}
			if (conversations.size === MAX_PER_CATEGORY || rows.length < batchSize) break;
			// Skip the rest of a matched thread. Unverified HTML may still hide a hit.
			const last = rows.at(-1);
			if (last && (!visible(last) || conversations.has(last.id))) {
				after = { at: last.lastActiveAt, id: last.id };
				conversationOffset = 0;
			} else conversationOffset += batchSize;
		}
		if (pendingTitle && conversations.size < MAX_PER_CATEGORY) {
			conversations.set(pendingTitle.id, pendingTitle);
		}
		// Find uses the stored title or the first live text message, at most one row per hit.
		const untitled = [...conversations.values()].filter((hit) => !hit.title).map((hit) => hit.id);
		const titleSources =
			untitled.length > 0 ? await firstConversationSearchTexts(db, untitled) : [];
		const firstByThread = new Map(titleSources.map((row) => [row.threadId, row]));
		const conversationHits = [...conversations.values()].map((hit) => {
			if (hit.title) return hit;
			const first = firstByThread.get(hit.id);
			const label = first?.html && first.text ? appSummary(first.text) : first?.text;
			return { ...hit, title: label?.trim().slice(0, 80) || "Untitled conversation" };
		});

		for (let offset = 0; appMessageHits.length < MAX_PER_CATEGORY; offset += batchSize) {
			const rows = await searchParticipantContent(
				db,
				userId,
				pattern,
				appPattern,
				"app",
				offset,
				batchSize,
			);
			const visible = await visibility(rows);
			for (const row of rows) {
				if (!visible(row)) continue;
				if (!(row.messageId && row.messageAt && row.text)) continue;
				const title = appTitle(row.text);
				const snippet = firstExcerpt([appSummary(row.text), title], query);
				if (!snippet) continue;
				appMessageHits.push({
					kind: "message",
					id: row.messageId,
					title: title ?? "An app",
					snippet,
					team: null,
					at: row.messageAt,
					on: { kind: "thread", id: row.id },
				});
				if (appMessageHits.length === MAX_PER_CATEGORY) break;
			}
			if (rows.length < batchSize) break;
		}

		// ── Work ───────────────────────────────────────────────────────────────
		const taskRows = await work.list(db, "task", {
			text: query,
			parentTaskId: null,
			limit: MAX_PER_CATEGORY,
		});

		// ── Documents ──────────────────────────────────────────────────────────
		const documentResult = await searchDocuments(ctx, { text: query, limit: MAX_PER_CATEGORY });
		const documentRows = documentResult.ok ? documentResult.data : [];

		const teamIds = [
			...taskRows.map((t) => t.teamId),
			...documentRows.flatMap((d) => (d.scopeKind === "team" && d.scopeId ? [d.scopeId] : [])),
		];
		const teamRows = teamIds.length > 0 ? await listTeams(db, { ids: [...new Set(teamIds)] }) : [];
		const teamName = new Map(teamRows.map((t) => [t.id, t.name]));

		const workHits: Hit[] = taskRows.map((row) => ({
			id: row.id,
			title: row.title,
			snippet: firstExcerpt(
				[
					row.descriptionFormat === "html" ? appSummary(row.description ?? "") : row.description,
					row.title,
				],
				query,
			),
			team: teamName.get(row.teamId) ?? null,
			at: row.updatedAt,
		}));
		const documentHit = (row: DocumentRow): Hit => ({
			id: row.id,
			title: row.title,
			snippet: firstExcerpt(
				[row.format === "html" ? appSummary(row.body) : row.body, row.title],
				query,
			),
			team: row.scopeKind === "team" ? (teamName.get(row.scopeId ?? "") ?? null) : null,
			at: row.updatedAt,
		});
		const documentHits = documentRows.filter((row) => row.format !== "html").map(documentHit);
		const appHits: AppHit[] = [
			...documentRows
				.filter((row) => row.format === "html")
				.map(
					(row): AppHit => ({
						...documentHit(row),
						kind: "document",
						on:
							(row.parentKind === "thread" || row.parentKind === "task") && row.parentId
								? { kind: row.parentKind, id: row.parentId }
								: null,
					}),
				),
			...appMessageHits,
		];

		return c.json({
			conversations: conversationHits,
			work: workHits,
			documents: documentHits,
			apps: appHits,
		});
	});

	return router;
}
