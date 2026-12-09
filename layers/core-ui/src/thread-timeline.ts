import {
	type AnswerPayload,
	type DocumentRow,
	type HuddlePayload,
	isRedactedPayload,
	type Message,
	type ReviewPayload,
	type Task,
	type VerdictPayload,
} from "@hyperidle/domain-model";
import { NEED_WORDS, STATE_WORDS } from "./sidebar-lists";

/**
 * A thread read top to bottom. Messages from one sender close together read as one block; a
 * verdict or an answer is a small event, since the card it resolves shows the result in place;
 * the work item the thread handed off sits where it was minted; a finished stretch of agent work
 * is one event.
 */
export type Entry =
	| {
			readonly kind: "said";
			readonly key: string;
			readonly senderId: string;
			readonly at: string;
			readonly messages: readonly Message[];
	  }
	| { readonly kind: "event"; readonly key: string; readonly text: string }
	| { readonly kind: "task"; readonly key: string; readonly task: Task }
	| { readonly kind: "made"; readonly key: string; readonly doc: DocumentRow }
	| {
			readonly kind: "huddle";
			readonly key: string;
			readonly huddleMessage: Message;
			/** Plain messages sent during the huddle (the ones with payload.huddle set). */
			readonly messages: readonly Message[];
	  };

/** One sender's messages this close together share one name and time. */
const RUN_MS = 5 * 60_000;
const MINUTE = 60_000;

/** "12m", "1h", "4h 20m". */
export function duration(ms: number): string {
	const minutes = Math.max(1, Math.round(ms / MINUTE));
	if (minutes < 60) return `${minutes}m`;
	const rest = minutes % 60;
	return rest === 0 ? `${Math.floor(minutes / 60)}h` : `${Math.floor(minutes / 60)}h ${rest}m`;
}

type Stamp =
	| { at: string; rank: 0; message: Message }
	| { at: string; rank: 1; task: Task }
	| { at: string; rank: 1; doc: DocumentRow };

/**
 * `messages` oldest first. `who(id)` names a sender the way an event says it ("You", "Maya").
 * `made` is what was made in the thread: it sits where it was made.
 */
export function timeline(
	messages: readonly Message[],
	tasks: readonly Task[],
	who: (id: string) => string,
	made: readonly DocumentRow[] = [],
): Entry[] {
	const reviewTitle = new Map(
		messages
			.filter((m) => m.type === "review" && !isRedactedPayload(m.payload))
			.map((m) => [m.id, (m.payload as ReviewPayload).title]),
	);
	const stamps: Stamp[] = [
		...messages.map((message): Stamp => ({ at: message.createdAt, rank: 0, message })),
		...tasks.map((task): Stamp => ({ at: task.createdAt, rank: 1, task })),
		...made.map((doc): Stamp => ({ at: doc.createdAt, rank: 1, doc })),
	].sort((a, b) => a.at.localeCompare(b.at) || a.rank - b.rank);

	const out: Entry[] = [];
	/** huddle message id → index of the huddle Entry in `out`, for appending fold messages. */
	const huddleIndex = new Map<string, number>();
	for (const s of stamps) {
		if (s.rank === 1) {
			out.push(
				"task" in s
					? { kind: "task", key: `task-${s.task.id}`, task: s.task }
					: { kind: "made", key: `made-${s.doc.id}`, doc: s.doc },
			);
			continue;
		}
		const m = s.message;
		if (m.type === "huddle") {
			const idx = out.length;
			out.push({ kind: "huddle", key: m.id, huddleMessage: m, messages: [] });
			huddleIndex.set(m.id, idx);
			continue;
		}
		if (m.type === "plain") {
			const huddleId = (m.payload as { huddle?: unknown }).huddle;
			if (typeof huddleId === "string") {
				const idx = huddleIndex.get(huddleId);
				if (idx !== undefined) {
					const entry = out[idx];
					if (entry?.kind === "huddle") {
						out[idx] = { ...entry, messages: [...entry.messages, m] };
					}
					continue;
				}
			}
		}
		if ((m.type === "verdict" || m.type === "answer") && !isRedactedPayload(m.payload)) {
			out.push({ kind: "event", key: m.id, text: resolvedWords(m, who, reviewTitle) });
			continue;
		}
		const last = out.at(-1);
		const lastAt = last?.kind === "said" ? last.messages.at(-1)?.createdAt : undefined;
		if (
			last?.kind === "said" &&
			last.senderId === m.senderId &&
			lastAt !== undefined &&
			Date.parse(m.createdAt) - Date.parse(lastAt) <= RUN_MS
		) {
			out[out.length - 1] = { ...last, messages: [...last.messages, m] };
		} else
			out.push({ kind: "said", key: m.id, senderId: m.senderId, at: m.createdAt, messages: [m] });
	}
	return out;
}

function resolvedWords(
	m: Message,
	who: (id: string) => string,
	reviewTitle: ReadonlyMap<string, string>,
): string {
	const by = who(m.senderId);
	if (m.type === "answer") {
		const a = m.payload as AnswerPayload;
		return a.option !== undefined
			? `${by} went with ${a.option}`
			: `${by} answered: ${a.text ?? ""}`;
	}
	const v = m.payload as VerdictPayload;
	const title = reviewTitle.get(v.resolvesMessageId) ?? "the review";
	return v.decision === "approve" ? `${by} approved ${title}` : `${by} rejected ${title}`;
}

/** The work item's state in words, and the dot beside it. */
export function workState(
	task: Task,
	openReviews: number,
): { readonly words: string; readonly dot: "" | "live" | "wait" | "done" } {
	if (task.need === "review" && openReviews > 0)
		return {
			words: `${NEED_WORDS.review} · ${openReviews} ${openReviews === 1 ? "review" : "reviews"}`,
			dot: "wait",
		};
	if (task.need) return { words: NEED_WORDS[task.need], dot: "wait" };
	const dot = task.state === "in_progress" ? "live" : task.state === "done" ? "done" : "";
	return { words: STATE_WORDS[task.state], dot };
}

/** A message's time: just the clock today, the day before it otherwise. */
export function clock(iso: string, now: number = Date.now()): string {
	const at = new Date(iso);
	const time = at.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
	const day = (d: Date) => new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
	const days = Math.round((day(new Date(now)) - day(at)) / 86_400_000);
	if (days === 0) return time;
	if (days === 1) return `yesterday ${time}`;
	if (days < 7) return `${at.toLocaleDateString("en-GB", { weekday: "short" })} ${time}`;
	return `${at.toLocaleDateString("en-GB", { day: "numeric", month: "short" })} ${time}`;
}

/** A new conversation is named by its first line, without the @mentions that only bring people in. */
export function titleFrom(text: string, names: readonly string[]): string {
	let line = text.split("\n")[0] ?? "";
	for (const name of names) line = line.split(`@${name}`).join("");
	const said = line.replace(/\s+/g, " ").trim();
	// A title is short: the first sentence, and no more than fits on one line.
	const sentence = said.match(/^(.+?[.?!])(\s|$)/)?.[1] ?? said;
	const title =
		sentence.length <= TITLE_MAX
			? sentence
			: `${sentence.slice(0, TITLE_MAX).replace(/\s+\S*$/, "")}…`;
	return title || `With ${names.join(", ")}`;
}

const TITLE_MAX = 64;

/** "Huddle · Alice, Bob · 12m" or "Huddle · Alice, Bob · live" for ongoing ones. */
export function huddleLabel(payload: HuddlePayload, who: (id: string) => string): string {
	const seen = new Set<string>();
	const names = payload.people
		.filter((p) => {
			if (seen.has(p.id)) return false;
			seen.add(p.id);
			return true;
		})
		.map((p) => who(p.id))
		.join(", ");
	const durationStr = payload.endedAt
		? duration(Date.parse(payload.endedAt) - Date.parse(payload.startedAt))
		: "live";
	return `Huddle · ${names} · ${durationStr}`;
}

/** A step an agent took, in words a person reads: what it did, and to which file. */
export function stepFrom(tool: string, args: string): string {
	// The arguments arrive as JSON cut at a length, so fields are read out one by one.
	const field = (name: string): string | undefined => {
		const raw = args.match(new RegExp(`"${name}":"((?:[^"\\\\]|\\\\.)*)"`))?.[1];
		return raw === undefined ? undefined : (JSON.parse(`"${raw}"`) as string);
	};
	const file = field("file_path")?.split("/").pop();
	const name = tool.replace(/^mcp__[^_]+__/, "");
	switch (name) {
		case "Bash": {
			const command = field("command");
			return field("description") ?? (command ? `Ran ${command.slice(0, 80)}` : "Ran a command");
		}
		case "Read":
			return file ? `Read ${file}` : "Read a file";
		case "Edit":
		case "MultiEdit":
			return file ? `Changed ${file}` : "Changed a file";
		case "Write":
			return file ? `Wrote ${file}` : "Wrote a file";
		case "Grep":
		case "Glob": {
			const pattern = field("pattern");
			return pattern ? `Searched for ${pattern}` : "Searched";
		}
		default:
			return name;
	}
}

/**
 * What the banner of a running agent says. A run with an open review or question in the thread
 * is waiting on its answer, not working. `messages` oldest first; `who` names a person.
 */
export function runBanner(
	agentId: string,
	messages: readonly Message[],
	who: (id: string) => string,
	you: string,
	startedAt: string | null,
): string {
	const agent = who(agentId);
	const ask = [...messages]
		.reverse()
		.find(
			(m) =>
				m.senderId === agentId &&
				startedAt !== null &&
				Date.parse(m.createdAt) >= Date.parse(startedAt) &&
				(m.type === "review" || m.type === "questionnaire"),
		);
	if (!ask || ask.resolvedAt !== null || ask.redactedAt !== null)
		return `${agent} is working on this`;
	if (ask.type === "questionnaire") return `${agent} is waiting for an answer`;
	const reviewer = (ask.payload as ReviewPayload).reviewer;
	return reviewer === undefined || reviewer === you
		? `${agent} is waiting for your review`
		: `${agent} is waiting for ${who(reviewer)}'s review`;
}
