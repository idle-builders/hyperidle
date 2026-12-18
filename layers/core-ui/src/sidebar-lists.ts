import {
	type ChangeRow,
	type DocumentRow,
	type RunProgram,
	SYSTEM_ACTOR_ID,
	SYSTEM_ACTOR_NAME,
	type Task,
	type ThreadListRow,
	type UserRow,
	type UserView,
} from "@hyperidle/domain-model";

/**
 * The sidebar's lists, built from what the server says. Each list is in priority order: what you
 * owe first, then what is new to you, then the rest. "New to you" is an unread notification about
 * the thing.
 */

/** A status drawn as a mark instead of its word; the word stays on hover. */
export type Mark = "input" | "review" | "mention" | "queued" | "run" | "done" | "stopped";

/**
 * `state` is the status in words; `mark` draws it, and the need colour on a mark means a person is
 * needed. `yours` = you owe something (bold, listed first); `fresh` = something new you have not seen.
 */
export interface Item {
	id: string;
	title: string;
	state: string;
	mark?: Mark;
	who: string;
	age: string;
	yours?: boolean;
	fresh?: boolean;
	/** The team a task belongs to, so Work can be narrowed to one. */
	team?: string;
	/** Archived out of Inbox (threads: resolvedAt != null; tasks: archivedAt != null). */
	archived?: boolean;
	/** Pinned to the top of Conversations in My order. */
	pinned?: boolean;
	/** Can be archived right from the sidebar row (open threads without an owed ask, or done unarchived tasks). */
	canArchive?: boolean;
	/** Custom display order (pinned threads, tasks in My order). */
	position?: number;
	/** ISO timestamp for recency sorting in My order. */
	at?: string;
}

/** Splits an inbox list into Open (active/relevant) and Archived (collapsed). */
export function splitInbox(items: readonly Item[]): { open: Item[]; archived: Item[] } {
	const open: Item[] = [];
	const archived: Item[] = [];
	for (const i of items) {
		if (i.archived) archived.push(i);
		else open.push(i);
	}
	return { open, archived };
}

/** Conversations in My order: pinned speed-dial on top (by position), then all others by recency. */
export function conversationsByOrder(items: readonly Item[]): { pinned: Item[]; rest: Item[] } {
	const byAtDesc = (a: Item, b: Item) => (b.at ?? "").localeCompare(a.at ?? "");
	const pinned = items
		.filter((i) => i.pinned)
		.sort((a, b) => (a.position ?? 0) - (b.position ?? 0) || byAtDesc(a, b));
	const rest = items.filter((i) => !i.pinned).sort(byAtDesc);
	return { pinned, rest };
}

/** Work in My order: unarchived tasks in custom position order, archived quietly below by recency. */
export function workByOrder(items: readonly Item[]): Item[] {
	const byAtDesc = (a: Item, b: Item) => (b.at ?? "").localeCompare(a.at ?? "");
	const open = items
		.filter((i) => !i.archived)
		.sort((a, b) => (a.position ?? 0) - (b.position ?? 0) || byAtDesc(a, b));
	const archived = items.filter((i) => i.archived).sort(byAtDesc);
	return [...open, ...archived];
}

/** Keep the visible slots when filtering by team. Break ties without editing unrelated rows. */
export function positionChanges(
	rows: readonly Pick<Item, "id" | "position">[],
	fromId: string,
	toId: string,
) {
	const positions = new Map(rows.map((row) => [row.id, row.position ?? 0]));
	const ordered = reorderIds([...positions.keys()], fromId, toId);
	let previous = -1;
	return ordered.flatMap((id, index) => {
		const position = Math.max(previous + 1, rows[index]?.position ?? 0);
		previous = position;
		return positions.get(id) === position ? [] : [{ id, position }];
	});
}

/** Move `fromId` to the position of `toId`, returning the new ordered id list. */
export function reorderIds(ids: readonly string[], fromId: string, toId: string): string[] {
	if (fromId === toId) return [...ids];
	const from = ids.indexOf(fromId);
	const to = ids.indexOf(toId);
	if (from < 0 || to < 0) return [...ids];
	const next = [...ids];
	const [moved] = next.splice(from, 1);
	if (moved !== undefined) next.splice(to, 0, moved);
	return next;
}

/** A node of the knowledge tree; a team's space sits at the top of it. */
export interface Doc {
	id: string;
	title: string;
	/** The team whose space it is in. */
	team: string;
	icon?: string;
	note?: string;
	children?: Doc[];
	space?: boolean;
}

export interface Team {
	id: string;
	name: string;
	isGlobal: boolean;
	defaultRunnerId: string | null;
}

type InboxRow = NonNullable<UserView["inbox"]>[number];
/** A person's notifications: inbox rows about something that changed. */
export type Inbox = readonly (InboxRow & { readonly change: ChangeRow })[];

/** The rows a window shows — every one of a person's rows is about a change. */
export function notificationsOf(rows: UserView["inbox"]): Inbox {
	return (rows ?? []).filter(
		(r): r is InboxRow & { readonly change: ChangeRow } => r.change !== null,
	);
}
type Names = ReadonlyMap<string, string>;

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;

/** How long ago, the way a list row says it: now, 12m, 8h, yesterday, Mon, 3 Sep. */
/** "1 task", "6 tasks". */
export function countTasks(n: number): string {
	return `${n} ${n === 1 ? "task" : "tasks"}`;
}

export function age(iso: string, now: number = Date.now()): string {
	const at = new Date(iso);
	const ms = now - at.getTime();
	if (ms < MINUTE) return "now";
	if (ms < 60 * MINUTE) return `${Math.floor(ms / MINUTE)}m`;
	if (ms < DAY) return `${Math.floor(ms / (60 * MINUTE))}h`;
	if (ms < 2 * DAY) return "yesterday";
	if (ms < 7 * DAY) return at.toLocaleDateString("en-GB", { weekday: "short" });
	return at.toLocaleDateString("en-GB", { day: "numeric", month: "short" });
}

/** Two letters: a first and last initial, or the first two letters of a one-word name. */
export function initials(name: string): string {
	const words = name.trim().split(/\s+/);
	const letters = words.length > 1 ? words.map((w) => w[0] ?? "").join("") : (words[0] ?? "");
	return letters.slice(0, 2).toUpperCase();
}

/** The program as a run's name spells it: "claude" → "Claude", as in "Claude for Finn". */
export function programName(program: string): string {
	return program.charAt(0).toUpperCase() + program.slice(1).toLowerCase();
}

/** A program's two letters on its runs' avatars, so a Claude run and a Codex run look different. */
export function programMark(program: string): string {
	return PROGRAM_MARKS[program] ?? program.slice(0, 2).toUpperCase();
}

const PROGRAM_MARKS: Readonly<Record<string, string>> = {
	claude: "CL",
	codex: "CX",
} satisfies Record<RunProgram, string>;

/** A run's full name identifies the program and the person it works for. */
export function shortName(u: { readonly name: string; readonly run?: boolean }): string {
	return u.run ? u.name : (u.name.split(" ")[0] ?? u.name);
}

export function namesOf(
	users: readonly Pick<UserRow, "id" | "name" | "run">[],
): Map<string, string> {
	// The system sender is hidden from the user list, yet its notices are read in threads.
	return new Map([
		[SYSTEM_ACTOR_ID, SYSTEM_ACTOR_NAME],
		...users.map((u): [string, string] => [u.id, shortName(u)]),
	]);
}

/** Every team anyone is in, sorted by name. */
export function teamsOf(users: readonly UserRow[]): Team[] {
	const byId = new Map(users.flatMap((u) => u.teams).map((t) => [t.id, t]));
	return [...byId.values()].sort((a, b) => a.name.localeCompare(b.name));
}

/** Unread notifications, by the id of what they are about. */
function unreadAbout(inbox: Inbox, object: ChangeRow["object"]): Map<string, ChangeRow> {
	return new Map(
		inbox
			.filter((r) => r.readAt === null && r.change.object === object)
			.map((r) => [r.change.objectId, r.change]),
	);
}

/** Priority order, stable within a rank. */
function ranked(items: Item[], rank: (i: Item) => number): Item[] {
	return items
		.map((i, n) => ({ i, n }))
		.sort((a, b) => rank(a.i) - rank(b.i) || a.n - b.n)
		.map((x) => x.i);
}

export const NEED_WORDS = { stuck: "Stuck", input: "Needs input", review: "Needs review" } as const;
/** A person paused it: the agents finish and wait, or stopped where they were. */
export const PAUSE_WORDS = { hold: "On hold", stopped: "Stopped" } as const;

export function conversationItems(
	threads: readonly ThreadListRow[],
	you: string,
	names: Names,
	inbox: Inbox,
): Item[] {
	const unread = unreadAbout(inbox, "thread");
	const items = threads.map((t): Item => {
		const base = {
			id: t.id,
			title: t.computedTitle,
			age: age(t.lastActiveAt),
			pinned: t.pinned,
			position: t.position,
			at: t.lastActiveAt,
		};
		const last = t.lastSenderId === you ? "You" : (names.get(t.lastSenderId ?? "") ?? "");
		// A mention waits on you until you have read what you were told about it.
		if (t.mentionsYou && unread.has(t.id))
			return { ...base, state: "Mentioned you", mark: "mention", who: last, yours: true };
		if (t.need === "review")
			return { ...base, state: NEED_WORDS.review, mark: "review", who: last, yours: true };
		if (t.need)
			return {
				...base,
				state: NEED_WORDS[t.need],
				mark: "input",
				who: `${last} asks`,
				yours: true,
			};
		const reply = unread.get(t.id);
		if (reply)
			return {
				...base,
				state: "New reply",
				who: names.get(reply.actor) ?? "",
				fresh: true,
				canArchive: true,
			};
		const archived = t.resolvedAt !== null && t.resolvedAt !== undefined;
		return {
			...base,
			state: last ? `${last}:` : "",
			who: t.lastMessagePreview ?? "",
			archived,
			canArchive: !archived,
		};
	});
	return ranked(items, (i) => (i.yours ? 0 : i.fresh ? 1 : 2));
}

export const STATE_WORDS: Record<Task["state"], string> = {
	proposed: "Queued",
	accepted: "Queued",
	in_progress: "Under way",
	blocked: "Stuck",
	review: "Needs review",
	hold: "Waits",
	done: "Done",
	killed: "Stopped",
};

/**
 * Drawn with the graph's marks: a need wins unless the task is paused, and stuck shares the question
 * mark. A state alone never draws a need mark; the server already turns a blocked task into "stuck".
 */
const STATE_MARKS: Record<Task["state"], Mark> = {
	proposed: "queued",
	accepted: "queued",
	in_progress: "run",
	blocked: "run",
	review: "run",
	hold: "queued",
	done: "done",
	killed: "stopped",
};

function markOf(t: Task): Mark {
	if (t.paused === "stopped") return "stopped";
	if (!t.paused && t.need) return t.need === "review" ? "review" : "input";
	return STATE_MARKS[t.state];
}

/** Root tasks only: the agent owns them, so nothing here is yours — the review is in Conversations. */
export function workItems(tasks: readonly Task[], names: Names, inbox: Inbox): Item[] {
	const kids = new Map<string, Task[]>();
	for (const t of tasks)
		if (t.parentTaskId) kids.set(t.parentTaskId, [...(kids.get(t.parentTaskId) ?? []), t]);
	const leaves = (t: Task): Task[] => {
		const under = kids.get(t.id) ?? [];
		return under.length === 0 ? [t] : under.flatMap(leaves);
	};
	const unread = unreadAbout(inbox, "task");
	const items = tasks
		.filter((t) => t.parentTaskId === null && t.state !== "killed")
		.map((t): Item => {
			const parts = kids.has(t.id) ? leaves(t) : [];
			const done = parts.filter((p) => p.state === "done").length;
			const state = t.paused
				? PAUSE_WORDS[t.paused]
				: t.need
					? NEED_WORDS[t.need]
					: parts.length > 0 && t.state !== "done"
						? `${done} of ${parts.length} done`
						: STATE_WORDS[t.state];
			const archived = t.archivedAt !== null && t.archivedAt !== undefined;
			return {
				id: t.id,
				title: t.title,
				state,
				mark: markOf(t),
				who: names.get(t.ownerAgentId ?? "") ?? "",
				age: age(t.updatedAt),
				fresh: unread.has(t.id),
				team: t.teamId,
				archived,
				canArchive: t.state === "done" && !archived,
				position: t.position,
				at: t.updatedAt,
			};
		});
	const needs: ReadonlySet<string> = new Set(Object.values(NEED_WORDS));
	return ranked(items, (i) => (i.fresh ? 0 : needs.has(i.state) ? 1 : i.state === "Done" ? 3 : 2));
}

/** Drafts someone else wrote wait for you to publish them; then what changed since you looked. */
export function knowledgeItems(
	docs: readonly DocumentRow[],
	you: string,
	names: Names,
	teams: readonly Team[],
	inbox: Inbox,
): Item[] {
	const drafts = docs
		.filter((d) => d.status === "proposed" && d.updatedBy !== you)
		.map(
			(d): Item => ({
				id: d.id,
				title: d.title,
				state: "Publish?",
				mark: "review",
				who: `draft by ${names.get(d.updatedBy) ?? "someone"}`,
				age: age(d.updatedAt),
				yours: true,
			}),
		);
	const byId = new Map(docs.map((d) => [d.id, d]));
	const edited = [...unreadAbout(inbox, "document").values()].flatMap((c): Item[] => {
		const d = byId.get(c.objectId);
		if (!d || drafts.some((x) => x.id === d.id)) return [];
		const space = teams.find((t) => t.id === d.scopeId)?.name ?? "";
		const who = names.get(c.actor) ?? "someone";
		return [
			{
				id: d.id,
				title: d.title,
				state: `Edited by ${who}`,
				who: space,
				age: age(c.at),
				fresh: true,
			},
		];
	});
	return [...drafts, ...edited];
}

/** What a tree row says beside its title: that it is an app, that it is a draft. */
function noteOf(d: DocumentRow): { note?: string } {
	const words = [d.format === "html" && "app", d.status === "proposed" && "draft"].filter(Boolean);
	return words.length > 0 ? { note: words.join(" · ") } : {};
}

/** One space per team at the top, then each team's documents as they nest. */
export function knowledgeTree(docs: readonly DocumentRow[], teams: readonly Team[]): Doc[] {
	const sorted = [...docs].sort(
		(a, b) => a.position - b.position || a.title.localeCompare(b.title),
	);
	const under = (parent: (d: DocumentRow) => boolean): Doc[] =>
		sorted.filter(parent).map((d) => {
			const children = under((c) => c.parentKind === "document" && c.parentId === d.id);
			return {
				id: d.id,
				title: d.title,
				team: d.scopeId ?? "",
				...(d.icon ? { icon: d.icon } : {}),
				...noteOf(d),
				...(children.length > 0 ? { children } : {}),
			};
		});
	return teams.map((t) => ({
		id: t.id,
		title: t.name,
		team: t.id,
		space: true,
		children: under((d) => d.scopeId === t.id && d.parentKind === null),
	}));
}

/** The first document down the tree, the way it reads top to bottom; team spaces are not pages. */
export function firstDoc(tree: readonly Doc[]): string | undefined {
	for (const d of tree) {
		if (!d.space) return d.id;
		const inside = firstDoc(d.children ?? []);
		if (inside) return inside;
	}
	return undefined;
}

/** Whether a message names you with an @mention. */
function mentions(change: ChangeRow, you: string): boolean {
	const refs = (change.after.payload as { refs?: unknown } | undefined)?.refs;
	return (
		Array.isArray(refs) &&
		refs.some(
			(r: { kind?: unknown; identityId?: unknown }) => r.kind === "mention" && r.identityId === you,
		)
	);
}

/** What a notification says happened, in words. */
export function noteWhat(change: ChangeRow, names: Names, you: string): string {
	const who = names.get(change.actor) ?? "Someone";
	const after = change.after;
	if (change.object === "task" && after.state === "done") return `Task done · ${who}`;
	if (change.object === "task" && after.state === "blocked") return `${who} is stuck`;
	if (change.object === "document" && after.status === "active") return `Published · ${who}`;
	if (change.object === "document" && change.kind === "changed") return `Edited by ${who}`;
	if (change.object === "thread" && after.type === "review") return `${who} raised a review`;
	if (change.object === "thread" && after.type === "questionnaire") return `${who} asks`;
	if (change.kind === "message" && after.type === "huddle") return `${who} started a huddle`;
	if (change.kind === "message")
		return mentions(change, you) ? `Mentioned you · ${who}` : `New reply · ${who}`;
	if (change.kind === "created") return `New ${change.object} · ${who}`;
	return `${who} changed it`;
}

/**
 * While you focus on a document the conversation list holds still: how many conversations are new
 * or have moved since it was held, by when each was last active then.
 */
export function newSince(
	held: ReadonlyMap<string, string>,
	now: readonly { readonly id: string; readonly lastActiveAt: string }[],
): number {
	return now.filter((t) => {
		const was = held.get(t.id);
		return was === undefined || t.lastActiveAt > was;
	}).length;
}
