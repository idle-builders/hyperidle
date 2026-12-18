/** How a thread reads top to bottom, and how its work item says where it is. */
import type { DocumentRow, HuddlePayload, Message, Task } from "@hyperidle/domain-model";
import { describe, expect, test } from "vitest";
import {
	clock,
	duration,
	huddleLabel,
	runBanner,
	stepFrom,
	timeline,
	titleFrom,
	workState,
} from "./thread-timeline";

const at = (hhmm: string) => `2026-10-20T${hhmm}:00.000Z`;
const msg = (id: string, senderId: string, hhmm: string, type: Message["type"], payload: unknown) =>
	({
		id,
		threadId: "t",
		senderId,
		type,
		payload,
		clientKey: `ck-${id}`,
		resolvedAt: null,
		deletedAt: null,
		redactedAt: null,
		createdAt: at(hhmm),
	}) satisfies Message;
const task = (t: Partial<Task>): Task => ({
	id: "task",
	parentTaskId: null,
	teamId: "team",
	ownerAgentId: "builder",
	title: "Explain the trial end",
	description: null,
	descriptionFormat: "markdown",
	doneWhen: [],
	state: "in_progress",
	dependencies: null,
	threadId: "t",
	notes: null,
	createdAt: at("08:13"),
	updatedAt: at("08:13"),
	outcomeVerdict: null,
	outcomeSummary: null,
	outcomeRecordedAt: null,
	outcomeRecordedBy: null,
	tokensActualJson: null,
	sourceDocumentId: null,
	completedAt: null,
	position: 0,
	reasons: [],
	need: null,
	paused: null,
	startedBy: null,
	workflowId: null,
	workflowStep: null,
	workflowRound: 0,
	reviewMessageId: null,
	archivedAt: null,
	...t,
});
const who = (id: string) => (id === "me" ? "You" : id === "maya" ? "Maya" : "Builder");
const made = (id: string, hhmm: string): DocumentRow => ({
	id,
	title: "Trial-end price",
	body: "<p>app</p>",
	format: "html",
	status: "active",
	slot: "ordinary",
	scopeKind: "team",
	scopeId: "team",
	parentKind: "thread",
	parentId: "t",
	position: 0,
	version: 1,
	updatedBy: "builder",
	createdAt: at(hhmm),
	updatedAt: at(hhmm),
	readCount: 0,
	lastReadAt: null,
	sessionUseCount: 0,
	lastUsedAt: null,
	discipline: null,
	icon: null,
	as: "artifact",
});

describe("timeline", () => {
	test("events, the work item where it was minted, answers and verdicts as events", () => {
		const entries = timeline(
			[
				msg("1", "maya", "08:12", "plain", { text: "Three tickets" }),
				msg("2", "me", "08:13", "plain", { text: "@Builder take it" }),
				msg("3", "builder", "08:13", "plain", { text: "Taking it" }),
				msg("4", "builder", "12:31", "questionnaire", {
					title: "Name?",
					question: "",
					options: ["Your first bill", "Plan starts"],
				}),
				msg("5", "me", "12:40", "answer", { resolvesMessageId: "4", option: "Your first bill" }),
				msg("6", "builder", "12:48", "plain", { text: "Went with it" }),
				msg("7", "builder", "12:49", "review", { title: "Trial-end explainer", reasoning: [] }),
				msg("8", "me", "15:20", "verdict", {
					decision: "reject",
					resolvesMessageId: "7",
					note: "Wrong",
				}),
				msg("9", "maya", "15:30", "verdict", { decision: "approve", resolvesMessageId: "7" }),
			],
			[task({})],
			who,
		);
		expect(
			entries.map((e) =>
				e.kind === "said"
					? `${e.senderId}: ${e.messages.map((m) => m.id).join(",")}`
					: e.kind === "task"
						? `strip ${e.task.id}`
						: e.kind === "event"
							? e.text
							: e.kind === "huddle"
								? `huddle ${e.huddleMessage.id}`
								: `made ${e.doc.id}`,
			),
		).toEqual([
			"maya: 1",
			"me: 2",
			"builder: 3",
			"strip task",
			"builder: 4",
			"You went with Your first bill",
			"builder: 6,7",
			"You rejected Trial-end explainer",
			"Maya approved Trial-end explainer",
		]);
	});

	test("what an agent made in the thread sits where it was made, between what was said", () => {
		const entries = timeline(
			[
				msg("1", "maya", "08:12", "plain", { text: "Can you show what people pay?" }),
				msg("2", "builder", "09:30", "plain", { text: "Here it is" }),
			],
			[],
			who,
			[made("app", "09:29")],
		);
		expect(entries.map((e) => (e.kind === "made" ? `made ${e.doc.id}` : e.key))).toEqual([
			"1",
			"made app",
			"2",
		]);
	});
});

describe("huddle fold", () => {
	const hp = (endedAt: string | null = null): HuddlePayload => ({
		startedAt: at("10:00"),
		endedAt,
		people: [{ id: "me", joinedAt: at("10:00"), leftAt: null }],
	});

	test("huddle message and marked plain messages fold into one huddle entry", () => {
		const entries = timeline(
			[
				msg("h1", "me", "10:00", "huddle", hp()),
				msg("p1", "maya", "10:01", "plain", { text: "hi there", huddle: "h1" }),
				msg("p2", "maya", "10:02", "plain", { text: "and another", huddle: "h1" }),
			],
			[],
			who,
		);
		expect(entries).toHaveLength(1);
		expect(entries[0]?.kind).toBe("huddle");
		const e = entries[0] as Extract<(typeof entries)[number], { kind: "huddle" }>;
		expect(e.messages.map((m) => m.id)).toEqual(["p1", "p2"]);
	});

	test("unmarked plain messages stay outside the huddle fold", () => {
		const entries = timeline(
			[
				msg("h1", "me", "10:00", "huddle", hp()),
				msg("p1", "maya", "10:01", "plain", { text: "in call", huddle: "h1" }),
				msg("p2", "maya", "10:02", "plain", { text: "outside" }),
			],
			[],
			who,
		);
		expect(entries).toHaveLength(2);
		expect(entries[0]?.kind).toBe("huddle");
		expect(entries[1]?.kind).toBe("said");
	});

	test("huddleLabel dedupes names when a person has rejoined", () => {
		const payload: HuddlePayload = {
			startedAt: at("10:00"),
			endedAt: null,
			people: [
				{ id: "me", joinedAt: at("10:00"), leftAt: at("10:05") },
				{ id: "maya", joinedAt: at("10:00"), leftAt: null },
				{ id: "me", joinedAt: at("10:10"), leftAt: null },
			],
		};
		const label = huddleLabel(payload, who);
		// "me" appears twice in people but must appear once in the label
		expect(label).toBe("Huddle · You, Maya · live");
	});

	test("huddleLabel says 'live' for an ongoing huddle", () => {
		expect(huddleLabel(hp(), who)).toContain("live");
	});

	test("huddleLabel shows duration when the huddle has ended", () => {
		const payload: HuddlePayload = {
			startedAt: at("10:00"),
			endedAt: at("10:12"),
			people: [{ id: "me", joinedAt: at("10:00"), leftAt: at("10:12") }],
		};
		expect(huddleLabel(payload, who)).toContain("12m");
	});
});

describe("workState", () => {
	test.each([
		{
			t: { need: "review" as const, state: "review" as const },
			reviews: 2,
			words: "Needs review · 2 reviews",
			dot: "wait",
		},
		{
			t: { need: "stuck" as const, state: "blocked" as const },
			reviews: 0,
			words: "Stuck",
			dot: "wait",
		},
		{ t: { state: "in_progress" as const }, reviews: 0, words: "Under way", dot: "live" },
		{ t: { state: "done" as const }, reviews: 0, words: "Done", dot: "done" },
		{ t: { state: "accepted" as const }, reviews: 0, words: "Queued", dot: "" },
	])("$words", ({ t, reviews, words, dot }) => {
		expect(workState(task(t), reviews)).toEqual({ words, dot });
	});
});

describe("duration and clock", () => {
	test.each([
		[12 * 60_000, "12m"],
		[60 * 60_000, "1h"],
		[260 * 60_000, "4h 20m"],
	])("%i ms is %s", (ms, words) => {
		expect(duration(ms)).toBe(words);
	});

	test("a message today shows its time; an older one names its day", () => {
		const now = new Date(2026, 9, 21, 15, 0).getTime();
		expect(clock(new Date(2026, 9, 21, 8, 12).toISOString(), now)).toBe("08:12");
		expect(clock(new Date(2026, 9, 20, 8, 12).toISOString(), now)).toBe("yesterday 08:12");
		expect(clock(new Date(2026, 9, 1, 8, 12).toISOString(), now)).toBe("1 Oct 08:12");
	});
});

describe("titleFrom", () => {
	test.each([
		[
			"Can we answer refund questions from the help centre? @Maya Chen",
			["Maya Chen"],
			"Can we answer refund questions from the help centre?",
		],
		["@Builder can you take a look\nmore below", ["Builder"], "can you take a look"],
		["@Maya Chen @Builder", ["Maya Chen", "Builder"], "With Maya Chen, Builder"],
		[
			"@Builder next for Streak, as one task with parts: a week view. Work on a branch.",
			["Builder"],
			"next for Streak, as one task with parts: a week view.",
		],
		[
			"@Builder please add export and import of all the data so I can move it to another browser later",
			["Builder"],
			"please add export and import of all the data so I can move it…",
		],
	])("%s", (text, names, title) => {
		expect(titleFrom(text, names)).toBe(title);
	});
});

describe("stepFrom", () => {
	test.each([
		[
			"Bash",
			'{"command":"sed -n \'1,70p\' styles.css","description":"Read round-3 palette"}',
			"Read round-3 palette",
		],
		["Bash", '{"command":"npm test"}', "Ran npm test"],
		["Read", '{"file_path":"/Users/x/code/streak/styles.css"}', "Read styles.css"],
		["Edit", '{"file_path":"/tmp/a/app.js","old_string":"x"}', "Changed app.js"],
		["Write", '{"file_path":"/tmp/a/test/browser.mjs","content":"…', "Wrote browser.mjs"],
		["Grep", '{"pattern":"currentStreak","path":"."}', "Searched for currentStreak"],
		["mcp__hyperidle__send_message", '{"threadId":"t"}', "send_message"],
	])("%s %s → %s", (tool, args, words) => {
		expect(stepFrom(tool, args)).toBe(words);
	});
});

describe("the banner of a run in the thread", () => {
	const who = (id: string) => (id === "me" ? "You" : id === "pat" ? "Pat" : "Claude");
	const review = (reviewer?: string) =>
		msg("r", "agent", "10:00", "review", { title: "Ship?", reasoning: [], reviewer });
	test.each([
		["no ask", [], "Claude is working on this"],
		["an open review for anyone", [review()], "Claude is waiting for your review"],
		["an open review for you", [review("me")], "Claude is waiting for your review"],
		["an open review for someone else", [review("pat")], "Claude is waiting for Pat's review"],
		[
			"an open question",
			[
				msg("q", "agent", "10:00", "questionnaire", {
					title: "Which?",
					question: "?",
					options: [],
				}),
			],
			"Claude is waiting for an answer",
		],
		["an answered review", [{ ...review(), resolvedAt: at("10:05") }], "Claude is working on this"],
		[
			"an unanswered review followed by a review the person answered",
			[review(), { ...review(), id: "r2", createdAt: at("10:03"), resolvedAt: at("10:05") }],
			"Claude is working on this",
		],
		[
			"an ask from before the run",
			[{ ...review(), createdAt: at("09:30") }],
			"Claude is working on this",
		],
		["a removed review", [{ ...review(), redactedAt: at("10:05") }], "Claude is working on this"],
		[
			"someone else's open review",
			[msg("r", "pat", "10:00", "review", { title: "x", reasoning: [] })],
			"Claude is working on this",
		],
	] as const)("%s", (_label, messages, text) => {
		expect(runBanner("agent", messages, who, "me", at("09:45"))).toBe(text);
	});
});
