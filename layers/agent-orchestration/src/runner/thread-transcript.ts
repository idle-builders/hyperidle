import {
	inlineRefSchema,
	type Message,
	proposedChangeSchema,
	questionnairePayloadSchema,
	reviewPayloadSchema,
	type ThreadView,
	verdictPayloadSchema,
} from "@hyperidle/domain-model";
import type { BakedRunRequest } from "@hyperidle/session-requests";

const MAX_DECISIONS = 12;
const MAX_REVISIONS = 8;
const MAX_RECENT_MESSAGES = 40;
const MAX_TRANSCRIPT_CHARS = 8_000;
const MAX_LINE_CHARS = 1_200;

/** Clip a string to at most `max` UTF-16 code units without splitting a surrogate pair. */
export function clipText(text: string, max: number): string {
	if (max <= 0) return "";
	if (text.length <= max) return text;
	if (max === 1) return "…";
	let end = max - 1;
	const code = text.charCodeAt(end - 1);
	if (end > 0 && code >= 0xd800 && code <= 0xdbff) end--;
	return `${text.slice(0, end)}…`;
}

export function visiblePayload(message: Message | undefined): Record<string, unknown> | undefined {
	if (!message || message.deletedAt !== null || message.redactedAt !== null) return undefined;
	if (!message.payload || typeof message.payload !== "object" || Array.isArray(message.payload)) {
		return undefined;
	}
	const payload = message.payload as Record<string, unknown>;
	return payload.redacted === true ? undefined : payload;
}

export function speakerLabel(thread: ThreadView, id: string): string {
	const member = thread.members.find((m) => m.id === id);
	return member ? `${member.name} (@${id}, ${member.isAgent ? "agent" : "person"})` : `@${id}`;
}

function formatPlainRefs(payload: Record<string, unknown>): string {
	const notes: string[] = [];
	if (Array.isArray(payload.refs)) {
		const entityRefs: string[] = [];
		for (const raw of payload.refs) {
			if (entityRefs.length >= 10) break;
			const parsed = inlineRefSchema.safeParse(raw);
			if (parsed.success && parsed.data.kind !== "mention") {
				entityRefs.push(`${parsed.data.kind}:${parsed.data.id}`);
			}
		}
		if (entityRefs.length > 0) notes.push(`[refs: ${entityRefs.join(", ")}]`);
	}
	if (payload.anchor && typeof payload.anchor === "object" && !Array.isArray(payload.anchor)) {
		const raw = payload.anchor as Record<string, unknown>;
		if (
			typeof raw.part === "string" &&
			raw.part.trim() &&
			typeof raw.label === "string" &&
			raw.label.trim()
		) {
			const reviewId =
				typeof raw.review === "string" && raw.review.trim() ? raw.review.trim() : undefined;
			const target = reviewId
				? `review:${reviewId} part:${raw.part.trim()}`
				: `part:${raw.part.trim()}`;
			notes.push(`[anchor: ${target} (${clipText(raw.label.trim(), 80)})]`);
		}
	}
	if (payload.change !== undefined) {
		const change = proposedChangeSchema.safeParse(payload.change);
		if (change.success) {
			const status = change.data.settled ? ` (${change.data.settled.state})` : "";
			notes.push(
				`[proposed change${status}: "${clipText(change.data.from, 140)}" → "${clipText(change.data.to, 140)}"]`,
			);
		}
	}
	return notes.length > 0 ? ` ${notes.join(" ")}` : "";
}

function formatReviewRefs(review: {
	readonly taskId?: string;
	readonly producedItemId?: string;
}): string {
	const refs: string[] = [];
	if (review.taskId) refs.push(`task:${review.taskId}`);
	if (review.producedItemId) refs.push(`document:${review.producedItemId}`);
	return refs.length > 0 ? ` [refs: ${refs.join(", ")}]` : "";
}

function formatVisibleMessage(
	thread: ThreadView,
	byId: ReadonlyMap<string, Message>,
	resolvedAskIds: ReadonlySet<string>,
	message: Message,
): string | undefined {
	const payload = visiblePayload(message);
	if (!payload) return undefined;

	if (message.type === "plain" && payload.format !== "html" && payload.notice === undefined) {
		if (typeof payload.text !== "string" || !payload.text.trim()) return undefined;
		const refs = formatPlainRefs(payload);
		const baseLimit = Math.max(200, MAX_LINE_CHARS - refs.length);
		return `${clipText(payload.text, baseLimit)}${refs}`;
	}

	if (message.type === "answer") {
		if (typeof payload.resolvesMessageId !== "string" || !payload.resolvesMessageId) {
			return undefined;
		}
		const answerValue =
			typeof payload.option === "string" && payload.option.trim()
				? payload.option
				: typeof payload.text === "string" && payload.text.trim()
					? payload.text
					: undefined;
		if (!answerValue) return undefined;
		const target = byId.get(payload.resolvesMessageId);
		const original = visiblePayload(target);
		if (!(target && original && target.type === "questionnaire")) return undefined;
		const question = questionnairePayloadSchema.safeParse(original);
		if (!question.success) return undefined;
		const addressed = `${speakerLabel(thread, message.senderId)} → ${speakerLabel(thread, target.senderId)}`;
		return `${addressed} answered questionnaire ${target.id} (${clipText(question.data.title, 160)}): ${clipText(question.data.question, 300)}\nAnswer: ${clipText(answerValue, 500)}`;
	}

	if (message.type === "verdict") {
		const verdict = verdictPayloadSchema.safeParse(payload);
		if (!verdict.success) return undefined;
		const target = byId.get(verdict.data.resolvesMessageId);
		const original = visiblePayload(target);
		if (!(target && original && target.type === "review")) return undefined;
		const review = reviewPayloadSchema.safeParse(original);
		if (!review.success) return undefined;
		const addressed = `${speakerLabel(thread, message.senderId)} → ${speakerLabel(thread, target.senderId)}`;
		const reviewer = review.data.reviewer;
		const revises = review.data.previousReviewId
			? ` (revising review ${review.data.previousReviewId})`
			: "";
		const note = verdict.data.note?.trim() ? ` — ${clipText(verdict.data.note.trim(), 500)}` : "";
		return `${addressed} gave a verdict on review ${target.id} (${clipText(review.data.title, 160)})${reviewer ? `, addressed to ${speakerLabel(thread, reviewer)}` : ""}${revises}: ${verdict.data.decision}${note}${formatReviewRefs(review.data)}`;
	}

	if (message.type === "review") {
		const review = reviewPayloadSchema.safeParse(payload);
		if (!review.success) return undefined;
		const hasPriorCorrection =
			Boolean(review.data.previousReviewId) || (review.data.changed?.length ?? 0) > 0;
		const hasDetail =
			hasPriorCorrection ||
			review.data.reasoning.length > 0 ||
			Boolean(review.data.producedItemId) ||
			!resolvedAskIds.has(message.id);
		if (!hasDetail) return undefined;
		const reviewer = review.data.reviewer;
		const revises = review.data.previousReviewId
			? `, revising review ${review.data.previousReviewId}`
			: "";
		const changed =
			review.data.changed && review.data.changed.length > 0
				? `; changed: ${review.data.changed
						.slice(0, 6)
						.map((line) => clipText(line, 120))
						.join("; ")}`
				: "";
		const reasoning =
			review.data.reasoning.length > 0
				? `; reasoning: ${review.data.reasoning
						.slice(0, 4)
						.map((line) => clipText(line, 120))
						.join("; ")}`
				: "";
		return `${speakerLabel(thread, message.senderId)} submitted review ${message.id} (${clipText(review.data.title, 160)})${reviewer ? `, addressed to ${speakerLabel(thread, reviewer)}` : ""}${revises}${changed}${reasoning}${formatReviewRefs(review.data)}`;
	}

	if (message.type === "questionnaire" && !resolvedAskIds.has(message.id)) {
		const question = questionnairePayloadSchema.safeParse(payload);
		if (!question.success) return undefined;
		return `${speakerLabel(thread, message.senderId)} asked questionnaire ${message.id} (${clipText(question.data.title, 160)}): ${clipText(question.data.question, 300)}`;
	}

	return undefined;
}

/** Format one visible answer or verdict message for live session delivery. */
export function formatDecisionLine(thread: ThreadView, replyId: string): string | undefined {
	if (thread.thread.deletedAt !== null) return undefined;
	const byId = new Map(thread.messages.map((message) => [message.id, message]));
	const reply = byId.get(replyId);
	if (!reply || (reply.type !== "answer" && reply.type !== "verdict")) return undefined;
	const formatted = formatVisibleMessage(thread, byId, new Set(), reply);
	return formatted ? clipText(formatted, MAX_LINE_CHARS) : undefined;
}

/** Only project text shown to the agent through its authorized thread read. */
export function threadTranscript(
	thread: ThreadView,
	priorityReplyId?: string,
): NonNullable<BakedRunRequest["transcript"]> {
	if (thread.thread.deletedAt !== null) return [];
	const byId = new Map(thread.messages.map((message) => [message.id, message]));
	const resolvedAskIds = new Set<string>();
	for (const message of thread.messages) {
		if (message.type !== "answer" && message.type !== "verdict") continue;
		const payload = visiblePayload(message);
		if (typeof payload?.resolvesMessageId === "string") {
			resolvedAskIds.add(payload.resolvesMessageId);
		}
	}
	const priorityReply = priorityReplyId ? byId.get(priorityReplyId) : undefined;
	const decisions = thread.messages.filter((m) => m.type === "answer" || m.type === "verdict");
	const revisions = thread.messages.filter((m) => {
		if (m.type !== "review") return false;
		const payload = visiblePayload(m);
		return Boolean(
			payload &&
				(typeof payload.previousReviewId === "string" ||
					(Array.isArray(payload.changed) && payload.changed.length > 0)),
		);
	});
	const candidates = new Set([
		...(priorityReply ? [priorityReply] : []),
		...decisions.slice(0, MAX_DECISIONS),
		...revisions.slice(0, MAX_REVISIONS),
		...thread.messages.slice(0, MAX_RECENT_MESSAGES),
	]);
	const rows = new Map<string, NonNullable<BakedRunRequest["transcript"]>[number]>();
	let remaining = MAX_TRANSCRIPT_CHARS;
	for (const message of candidates) {
		if (remaining <= 0) break;
		const raw = formatVisibleMessage(thread, byId, resolvedAskIds, message);
		if (!raw?.trim()) continue;
		let text = clipText(raw, MAX_LINE_CHARS);
		if (text.length > remaining) {
			if (message.id === priorityReplyId || remaining >= 120) {
				text = clipText(text, remaining);
			} else {
				continue;
			}
		}
		if (!text.trim()) continue;
		remaining -= text.length;
		const member = thread.members.find((m) => m.id === message.senderId);
		rows.set(message.id, {
			senderId: message.senderId,
			senderName: member?.name,
			...(member ? { senderIsAgent: member.isAgent } : {}),
			type: "plain",
			payload: JSON.stringify({ text }),
		});
	}
	return thread.messages
		.flatMap((message) => {
			const row = rows.get(message.id);
			return row ? [row] : [];
		})
		.reverse();
}
