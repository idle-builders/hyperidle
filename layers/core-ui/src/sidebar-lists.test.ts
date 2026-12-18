/** How a person or agent is drawn in an avatar, how a task reads in Work, and what waits while you focus. */
import {
	type ChangeRow,
	type DocumentRow,
	SYSTEM_ACTOR_ID,
	type Task,
	type ThreadListRow,
} from "@hyperidle/domain-model";
import { describe, expect, test } from "vitest";
import {
	conversationItems,
	conversationsByOrder,
	countTasks,
	firstDoc,
	type Inbox,
	initials,
	knowledgeTree,
	namesOf,
	newSince,
	noteWhat,
	positionChanges,
	reorderIds,
	splitInbox,
	workByOrder,
	workItems,
} from "./sidebar-lists";

test("the system sender reads as HyperIdle even though no user list returns it", () => {
	expect(namesOf([]).get(SYSTEM_ACTOR_ID)).toBe("HyperIdle");
});

test("a person goes by their first name, a run by its whole name", () => {
	const names = namesOf([
		{ id: "tess", name: "Tess Lane" },
		{ id: "run", name: "Claude for Tess", run: true },
	]);
	expect(names.get("tess")).toBe("Tess");
	expect(names.get("run")).toBe("Claude for Tess");
});

test.each([
	["Maya Chen", "MC"],
	["Builder", "BU"],
	["Finn van Olsen", "FV"],
])("%s is %s", (name, letters) => {
	expect(initials(name)).toBe(letters);
});

const rootTask = (fields: Partial<Task>) =>
	({
		id: "t",
		parentTaskId: null,
		teamId: "team",
		ownerAgentId: "builder",
		title: "Trials",
		state: "in_progress",
		need: null,
		paused: null,
		updatedAt: "2026-10-21T09:00:00.000Z",
		...fields,
	}) as Task;

test.each([
	["stopped", "Stopped", "stopped"],
	["hold", "On hold", "run"],
	[null, "Needs input", "input"],
] as const)("a task paused %s reads %s in the Work list, marked %s", (paused, words, mark) => {
	const [item] = workItems([rootTask({ need: "input", paused })], new Map(), []);
	expect([item?.state, item?.mark]).toEqual([words, mark]);
});

test.each([
	["proposed", null, "queued"],
	["in_progress", null, "run"],
	["blocked", "stuck", "input"],
	["review", null, "run"],
	["done", null, "done"],
	["in_progress", "stuck", "input"],
	["in_progress", "review", "review"],
] as const)("a %s task that needs %s is marked %s in the Work list", (state, need, mark) => {
	expect(workItems([rootTask({ state, need })], new Map(), [])[0]?.mark).toBe(mark);
});

test.each([
	["input", "input"],
	["stuck", "input"],
	["review", "review"],
	[null, undefined],
] as const)("a conversation that needs %s is marked %s", (need, mark) => {
	const thread = {
		id: "th",
		computedTitle: "Trial pricing",
		lastActiveAt: "2026-10-21T09:00:00.000Z",
		lastSenderId: "maya",
		lastMessagePreview: "Which price?",
		mentionsYou: false,
		need,
	} as ThreadListRow;
	expect(conversationItems([thread], "finn", new Map(), [])[0]?.mark).toBe(mark);
});

test.each([
	["mentions you", "plain", "sam", "Mentioned you · Alex"],
	["mentions someone else", "plain", "kim", "New reply · Alex"],
	["starts a huddle", "huddle", "kim", "Alex started a huddle"],
])("a message that %s reads in the bell as %s", (_, type, you, words) => {
	const change = {
		id: "c",
		object: "thread",
		objectId: "th",
		kind: "message",
		actor: "alex",
		before: null,
		after: { type, payload: { refs: [{ kind: "mention", identityId: "sam" }] } },
		at: "2026-10-21T09:00:00.000Z",
	} satisfies ChangeRow;
	expect(noteWhat(change, new Map([["alex", "Alex"]]), you)).toBe(words);
});

test("while you focus, a new conversation and one with new activity wait; one that did not move does not", () => {
	const held = new Map([
		["quiet", "2026-10-21T09:00:00.000Z"],
		["moved", "2026-10-21T09:00:00.000Z"],
	]);
	const now = [
		{ id: "quiet", lastActiveAt: "2026-10-21T09:00:00.000Z" },
		{ id: "moved", lastActiveAt: "2026-10-21T09:05:00.000Z" },
		{ id: "new", lastActiveAt: "2026-10-21T09:06:00.000Z" },
	];
	expect(newSince(held, now)).toBe(2);
});

describe("countTasks", () => {
	test.each([
		[1, "1 task"],
		[6, "6 tasks"],
		[0, "0 tasks"],
	])("%i", (n, words) => {
		expect(countTasks(n)).toBe(words);
	});
});

test.each([
	["markdown", "active", undefined],
	["markdown", "proposed", "draft"],
	["html", "active", "app"],
	["html", "proposed", "app · draft"],
] as const)("a %s document that is %s says %s in the tree", (format, status, note) => {
	const doc = {
		id: "d",
		title: "Pricing",
		format,
		status,
		scopeId: "growth",
		parentKind: null,
		parentId: null,
		position: 0,
		icon: null,
	} as DocumentRow;
	const [space] = knowledgeTree(
		[doc],
		[{ id: "growth", name: "Growth" } as Parameters<typeof knowledgeTree>[1][number]],
	);
	expect(space?.children?.[0]?.note).toBe(note);
});

test("knowledge opens on the first document in the tree, skipping empty team spaces", () => {
	const tree = [
		{ id: "growth", title: "Growth", team: "growth", space: true, children: [] },
		{
			id: "support",
			title: "Support",
			team: "support",
			space: true,
			children: [{ id: "refunds", title: "Refunds", team: "support" }],
		},
	];
	expect(firstDoc(tree)).toBe("refunds");
	expect(
		firstDoc([{ id: "growth", title: "Growth", team: "growth", space: true }]),
	).toBeUndefined();
});

test.each([
	{ seen: "not read", readAt: null, words: "Mentioned you", mark: "mention" },
	{ seen: "read", readAt: "2026-10-21T10:00:00.000Z", words: "Maya:", mark: undefined },
])("a mention you have $seen reads $words in Conversations", ({ readAt, words, mark }) => {
	const thread = {
		id: "th",
		computedTitle: "Refund wording",
		lastActiveAt: "2026-10-21T09:00:00.000Z",
		lastSenderId: "maya",
		lastMessagePreview: "@Finn can you read it?",
		mentionsYou: true,
		need: null,
	} as ThreadListRow;
	const inbox: Inbox = [
		{
			id: "ib-1",
			reason: "message",
			followId: null,
			objectId: null,
			createdAt: "2026-10-21T09:00:00.000Z",
			change: {
				id: "c1",
				object: "thread",
				objectId: "th",
				kind: "message",
				actor: "maya",
				before: null,
				after: {},
				at: "2026-10-21T09:00:00.000Z",
			},
			seenAt: null,
			readAt,
		},
	];
	const names = new Map([["maya", "Maya"]]);
	const [item] = conversationItems([thread], "finn", names, inbox);
	expect([item?.state, item?.mark]).toEqual([words, mark]);
});

describe("inbox split and My order", () => {
	const thread = (fields: Partial<ThreadListRow>): ThreadListRow =>
		({
			id: "th",
			computedTitle: "Thread",
			lastActiveAt: "2026-10-21T09:00:00.000Z",
			lastSenderId: "maya",
			lastMessagePreview: "hi",
			mentionsYou: false,
			need: null,
			pinned: false,
			position: 0,
			resolvedAt: null,
			...fields,
		}) as ThreadListRow;

	test("conversations split resolved threads into archived unless they still need you", () => {
		const items = conversationItems(
			[
				thread({ id: "open", resolvedAt: null }),
				thread({ id: "done", resolvedAt: "2026-10-21T10:00:00.000Z" }),
				thread({ id: "needs", resolvedAt: "2026-10-21T10:00:00.000Z", need: "review" }),
			],
			"finn",
			new Map(),
			[],
		);
		const { open, archived } = splitInbox(items);
		expect(open.map((i) => i.id)).toEqual(["needs", "open"]);
		expect(archived.map((i) => i.id)).toEqual(["done"]);
		expect(open.find((i) => i.id === "open")?.canArchive).toBe(true);
		expect(open.find((i) => i.id === "needs")?.canArchive).toBeUndefined();
	});

	test("conversationsByOrder puts pinned first by position and rest by lastActiveAt with no archived bucket", () => {
		const items = conversationItems(
			[
				thread({ id: "p2", pinned: true, position: 2, lastActiveAt: "2026-10-21T12:00:00.000Z" }),
				thread({ id: "p1", pinned: true, position: 1, lastActiveAt: "2026-10-21T08:00:00.000Z" }),
				thread({
					id: "old",
					resolvedAt: "2026-10-21T07:00:00.000Z",
					lastActiveAt: "2026-10-21T07:00:00.000Z",
				}),
				thread({ id: "recent", lastActiveAt: "2026-10-21T11:00:00.000Z" }),
			],
			"finn",
			new Map(),
			[],
		);
		const { pinned, rest } = conversationsByOrder(items);
		expect(pinned.map((i) => i.id)).toEqual(["p1", "p2"]);
		expect(rest.map((i) => i.id)).toEqual(["recent", "old"]);
	});

	test("work keeps done tasks open until archived and marks only done unarchived tasks archivable", () => {
		const items = workItems(
			[
				rootTask({ id: "run", state: "in_progress", archivedAt: null, position: 2 }),
				rootTask({ id: "done-open", state: "done", archivedAt: null, position: 1 }),
				rootTask({
					id: "done-arch",
					state: "done",
					archivedAt: "2026-10-21T10:00:00.000Z",
					position: 0,
				}),
			],
			new Map(),
			[],
		);
		const { open, archived } = splitInbox(items);
		expect(open.map((i) => i.id)).toEqual(["run", "done-open"]);
		expect(archived.map((i) => i.id)).toEqual(["done-arch"]);
		expect(open.find((i) => i.id === "run")?.canArchive).toBe(false);
		expect(open.find((i) => i.id === "done-open")?.canArchive).toBe(true);
		expect(workByOrder(items).map((i) => i.id)).toEqual(["done-open", "run", "done-arch"]);
	});

	test("dragging preserves gaps for hidden teams and only writes changed positions", () => {
		const rows = [
			{ id: "a", position: 2 },
			{ id: "b", position: 5 },
			{ id: "c", position: 7 },
		];
		expect(positionChanges(rows, "b", "a")).toEqual([
			{ id: "b", position: 2 },
			{ id: "a", position: 5 },
		]);
		expect(
			positionChanges(
				[
					{ id: "a", position: 0 },
					{ id: "b", position: 0 },
				],
				"b",
				"a",
			),
		).toEqual([{ id: "a", position: 1 }]);
	});

	test("reorderIds moves an item to the target slot", () => {
		expect(reorderIds(["a", "b", "c"], "c", "a")).toEqual(["c", "a", "b"]);
		expect(reorderIds(["a", "b", "c"], "a", "c")).toEqual(["b", "c", "a"]);
		expect(reorderIds(["a", "b"], "a", "a")).toEqual(["a", "b"]);
	});
});
