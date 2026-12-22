import { messages, threads } from "@hyperidle/db";
import { computeThreadNeed } from "@hyperidle/domain-model";
import {
	and,
	desc,
	eq,
	inArray,
	isNotNull,
	isNull,
	ne,
	notExists,
	or,
	type SQL,
	sql,
} from "drizzle-orm";
import { alias } from "drizzle-orm/pg-core";
import type { ActionContext } from "./action-types.js";
import { readableThreadRows, type ThreadActionsDeps } from "./thread-actions.js";

type RequestCursor = { createdAt: string; messageId: string };

type RequestItem = RequestCursor & {
	threadId: string;
	kind: "questionnaire" | "review";
	senderId: string;
	title: string;
	taskId: string | null;
};

const other = alias(messages, "other");

function validJson(
	column: typeof messages.payload | typeof other.payload | typeof threads.participants,
): SQL {
	return sql`case when pg_input_is_valid(${column}, 'jsonb') then ${column}::jsonb end`;
}

function jsonString(json: SQL, key: "title" | "reviewer" | "taskId" | "previousReviewId") {
	const literal = sql.raw(`'${key}'`);
	return sql<
		string | null
	>`case when jsonb_typeof(${json}->${literal}) = 'string' then ${json}->>${literal} end`;
}

const payload = validJson(messages.payload);
const otherPayload = validJson(other.payload);
const participants = validJson(threads.participants);
const messageTime = sql`${messages.createdAt}::timestamptz`;
const otherTime = sql`${other.createdAt}::timestamptz`;
const title = jsonString(payload, "title");
const reviewer = jsonString(payload, "reviewer");
const taskId = jsonString(payload, "taskId");
const otherTaskId = jsonString(otherPayload, "taskId");
const otherPrevId = jsonString(otherPayload, "previousReviewId");

export function listRequests(
	ctx: ActionContext,
	input: { limit: number; before?: RequestCursor },
	deps: Pick<ThreadActionsDeps, "readableDocumentIds"> & {
		users: Pick<ThreadActionsDeps["users"], "listByIds">;
	},
) {
	return ctx.db.transaction(
		async (tx) => {
			const [viewer] = await deps.users.listByIds(tx, [ctx.actor]);
			const canReview = viewer?.kind === "human";
			const types = canReview ? ["questionnaire", "review"] : ["questionnaire"];

			// Match currentAsks in thread-actions.ts: superseded by a non-deleted
			// successor review naming previousReviewId, or by a later verdict-bearing
			// review from the same sender + thread + task (null == null).
			const notSuperseded = notExists(
				tx
					.select({ one: sql`1` })
					.from(other)
					.where(
						and(
							eq(other.threadId, messages.threadId),
							eq(other.type, "review"),
							isNull(other.deletedAt),
							ne(other.id, messages.id),
							or(
								sql`${otherPrevId} = ${messages.id}`,
								and(
									eq(other.senderId, messages.senderId),
									isNotNull(other.resolvedAt),
									sql`${otherTime} > ${messageTime}`,
									sql`${otherTaskId} is not distinct from ${taskId}`,
								),
							),
						),
					),
			);

			const threadPrefilter = or(
				inArray(threads.hostKind, ["document", "team", "factory"]),
				sql`jsonb_typeof(${participants}) = 'array' and ${participants} @> ${JSON.stringify([ctx.actor])}::jsonb`,
			);

			const questionShape = and(
				eq(messages.type, "questionnaire"),
				sql`jsonb_typeof(${payload}->'question') = 'string'`,
				sql`jsonb_typeof(${payload}->'options') = 'array'`,
			);
			const askShape = canReview
				? or(
						questionShape,
						and(
							eq(messages.type, "review"),
							sql`jsonb_typeof(${payload}->'reasoning') = 'array'`,
							sql`(${payload}->'reviewer' is null or ${reviewer} = ${ctx.actor})`,
							notSuperseded,
						),
					)
				: questionShape;

			const items: RequestItem[] = [];
			const threadAccess = new Map<string, boolean>();
			const batchSize = Math.min(Math.max(input.limit * 2, 25), 100);
			let cursor = input.before;

			while (items.length <= input.limit) {
				const batch = await tx
					.select({
						id: messages.id,
						threadId: messages.threadId,
						senderId: messages.senderId,
						type: messages.type,
						createdAt: messages.createdAt,
						title,
						reviewer,
						taskId,
						hostKind: threads.hostKind,
						hostId: threads.hostId,
						participants: threads.participants,
					})
					.from(messages)
					.innerJoin(threads, eq(threads.id, messages.threadId))
					.where(
						and(
							isNull(threads.deletedAt),
							isNull(messages.deletedAt),
							isNull(messages.resolvedAt),
							isNull(messages.redactedAt),
							ne(messages.senderId, ctx.actor),
							inArray(messages.type, types),
							threadPrefilter,
							sql`jsonb_typeof(${payload}) = 'object'`,
							sql`${payload}->'redacted' is distinct from 'true'::jsonb`,
							sql`${title} is not null and ${title} <> ''`,
							askShape,
							cursor &&
								sql`(${messageTime}, ${messages.id}) < (${cursor.createdAt}::timestamptz, ${cursor.messageId})`,
						),
					)
					.orderBy(desc(messageTime), desc(messages.id))
					.limit(batchSize);

				if (batch.length === 0) break;

				const unchecked = new Map<
					string,
					{ hostKind: string; hostId: string; participants: string }
				>();
				for (const row of batch) {
					if (!(threadAccess.has(row.threadId) || unchecked.has(row.threadId))) {
						unchecked.set(row.threadId, {
							hostKind: row.hostKind,
							hostId: row.hostId,
							participants: row.participants,
						});
					}
				}
				if (unchecked.size > 0) {
					const allowed = await readableThreadRows(
						{ db: tx, actor: ctx.actor },
						deps.readableDocumentIds,
						[...unchecked.entries()].map(([id, thread]) => ({ id, ...thread })),
					);
					const allowedIds = new Set(allowed.map(({ id }) => id));
					for (const id of unchecked.keys()) threadAccess.set(id, allowedIds.has(id));
				}

				for (const row of batch) {
					if (!(threadAccess.get(row.threadId) && row.title)) continue;
					const kind = row.type === "review" ? "review" : "questionnaire";
					if (
						!computeThreadNeed(ctx.actor, [
							{
								type: kind,
								senderId: row.senderId,
								senderIsAgent: false,
								...(kind === "review" && row.reviewer ? { reviewer: row.reviewer } : {}),
							},
						])
					) {
						continue;
					}
					items.push({
						threadId: row.threadId,
						messageId: row.id,
						kind,
						senderId: row.senderId,
						title: row.title,
						createdAt: row.createdAt,
						taskId: kind === "review" ? row.taskId : null,
					});
					if (items.length > input.limit) break;
				}

				if (batch.length < batchSize) break;
				const tail = batch.at(-1);
				if (!tail) break;
				cursor = { createdAt: tail.createdAt, messageId: tail.id };
			}

			const hasMore = items.length > input.limit;
			if (hasMore) items.pop();
			const last = items.at(-1);
			const next =
				hasMore && last ? { createdAt: last.createdAt, messageId: last.messageId } : null;
			return { ok: true, data: { items, next } } as const;
		},
		{ isolationLevel: "repeatable read", accessMode: "read only" },
	);
}
