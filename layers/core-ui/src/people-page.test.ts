import type {
	Task,
	ThreadListRow,
	UserRow,
	WorkflowStepView,
	WorkflowView,
} from "@hyperidle/domain-model";
import { describe, expect, it } from "vitest";
import {
	agentAssignmentLine,
	agentJobs,
	agentStand,
	applyMoveHereResult,
	crewOf,
	cronOf,
	cronWords,
	defaultRunnerName,
	EVENT_CHOICES,
	nextRunFromWorkflows,
	personStand,
	reportProblemUrl,
	runnerButtonState,
	startedJobs,
	startRowsForAgent,
	viewerMayTake,
	waitingJobs,
	workflowWhen,
} from "./people-page";

const NOW = Date.parse("2026-10-21T12:00:00.000Z");
const at = (hoursAgo: number) => new Date(NOW - hoursAgo * 3_600_000).toISOString();

const user = (id: string, u: Partial<UserRow> = {}): UserRow => ({
	id,
	kind: "human",
	name: id,
	role: "",
	status: "active",
	avatarUrl: null,
	createdAt: at(1000),
	agentCategory: null,
	ownerUserId: null,
	health: null,
	discipline: null,
	what: null,
	teams: [],
	edges: [],
	...u,
});
const product = { id: "t-product", name: "Product", isGlobal: false, defaultRunnerId: null };
const support = { id: "t-support", name: "Support", isGlobal: false, defaultRunnerId: null };

const task = (id: string, t: Partial<Task> = {}): Task => ({
	id,
	parentTaskId: null,
	teamId: product.id,
	ownerAgentId: "builder",
	title: id,
	description: null,
	descriptionFormat: "markdown",
	doneWhen: [],
	state: "in_progress",
	dependencies: null,
	threadId: `thr-${id}`,
	notes: null,
	createdAt: at(10),
	updatedAt: at(6),
	outcomeVerdict: null,
	outcomeSummary: null,
	outcomeRecordedAt: null,
	outcomeRecordedBy: null,
	tokensActualJson: null,
	sourceDocumentId: null,
	completedAt: null,
	position: 0,
	reasons: [],
	paused: null,
	startedBy: null,
	workflowId: null,
	workflowStepId: null,
	reviewMessageId: null,
	archivedAt: null,
	need: null,
	...t,
});

describe("a team's page", () => {
	it("lists each person with the agents that work for them there, you last", () => {
		const users = [
			user("finn", { name: "Finn", teams: [product, support] }),
			user("maya", { name: "Maya", teams: [support] }),
			user("builder", { kind: "ai", ownerUserId: "finn", teams: [product] }),
			user("designer", { kind: "ai", ownerUserId: "maya", teams: [support] }),
			user("old", { kind: "ai", ownerUserId: "finn", teams: [product], status: "retired" }),
		];
		const inSupport = crewOf(users, support.id, "finn");
		expect(inSupport.crews.map((c) => [c.person.id, c.agents.map((a) => a.id)])).toEqual([
			["maya", ["designer"]],
			["finn", []],
		]);
		const inProduct = crewOf(users, product.id, "finn");
		expect(inProduct.crews.map((c) => [c.person.id, c.agents.map((a) => a.id)])).toEqual([
			["finn", ["builder"]],
		]);
	});

	it("run rows in a team do not appear as agents on the team page", () => {
		const users = [
			user("finn", { name: "Finn", teams: [product] }),
			user("builder", { kind: "ai", ownerUserId: "finn", teams: [product] }),
			user("claude-run", { kind: "ai", run: true, ownerUserId: "finn", teams: [product] }),
		];
		const { crews, wholeTeam } = crewOf(users, product.id, "finn");
		expect(crews.map((c) => [c.person.id, c.agents.map((a) => a.id)])).toEqual([
			["finn", ["builder"]],
		]);
		expect(wholeTeam.map((a) => a.id)).toEqual([]);
	});
});

describe("a reason at a time", () => {
	it.each([
		["0 7 * * 1", "Every Monday at 07:00"],
		["30 16 * * 5", "Every Friday at 16:30"],
		["0 8 * * *", "Every day at 08:00"],
		["0 8 1 * *", "Every month on day 1 at 08:00"],
		["*/5 * * * *", "*/5 * * * *"],
	])("%s reads as %s", (cron, words) => {
		expect(cronWords(cron)).toBe(words);
	});

	it.each([
		["week", "Thursday", "08:00", "0 8 * * 4"],
		["day", "Thursday", "07:30", "30 7 * * *"],
		["month", "Thursday", "08:00", "0 8 1 * *"],
	] as const)("every %s on %s at %s is %s", (often, day, time, cron) => {
		expect(cronOf(often, day, time)).toBe(cron);
		expect(cronWords(cronOf(often, day, time))).not.toBe(cron);
	});
});

describe("an agent's list", () => {
	it("shows its unfinished parts, running first, and counts what it finished today", () => {
		const tasks = [
			task("trials", { ownerAgentId: "growth" }),
			task("build", { parentTaskId: "trials" }),
			task("email", { parentTaskId: "build" }),
			task("card", { parentTaskId: "build", need: "input" }),
			task("wire", { parentTaskId: "build", state: "accepted" }),
			task("utc", { state: "done", completedAt: at(2) }),
			task("old", { state: "done", completedAt: at(50) }),
		];
		const { on, doneToday } = agentJobs(tasks, "builder", "BU", NOW);
		expect(on.map((j) => [j.title, j.words, j.mark, j.needs ?? null, j.href])).toEqual([
			["card", "Needs input · 6h", "open", "input", "/work/trials?part=card"],
			["email", "Under way", "open", null, "/work/trials?part=email"],
			["wire", "Waits", "open", null, "/work/trials?part=wire"],
		]);
		expect(doneToday).toBe(1);
	});
});

describe("a person's lists", () => {
	const thread = (id: string, need: ThreadListRow["need"]): ThreadListRow => ({
		id,
		matchedMessageId: null,
		hostKind: "team",
		hostId: product.id,
		initiatorId: "builder",
		members: [],
		title: null,
		computedTitle: `About ${id}`,
		pinned: false,
		position: 0,
		resolvedAt: null,
		deletedAt: null,
		lastActiveAt: at(8),
		createdAt: at(9),
		need,
		lastMessagePreview: null,
		lastSenderId: null,
		mentionsYou: false,
	});

	it("waiting: the conversations with a review or a question, and the stand that counts them", () => {
		const waiting = waitingJobs(
			[thread("a", "review"), thread("b", null), thread("c", "stuck"), thread("d", "input")],
			NOW,
		);
		expect(waiting.map((j) => [j.title, j.words, j.needs])).toEqual([
			["About a", "Review · 8h", "review"],
			["About c", "Question · an agent waits · 8h", "input"],
			["About d", "Question · 8h", "input"],
		]);
		expect(personStand(waiting, true)).toBe("One review and 2 questions wait for you.");
		expect(personStand([], false)).toBe("Nothing waits for them.");
	});

	it("started: the unfinished tasks they started, each with whose it is and how far", () => {
		const tasks = [
			task("trials", { ownerAgentId: "growth", startedBy: "finn" }),
			task("part-done", { parentTaskId: "trials", state: "done" }),
			task("part-open", { parentTaskId: "trials", startedBy: "finn" }),
			task("explain", { need: "review", startedBy: "finn" }),
			task("utc", { state: "done", startedBy: "finn" }),
			task("refunds", { startedBy: "maya" }),
		];
		const jobs = startedJobs(
			tasks,
			"finn",
			new Map([
				["growth", "Growth"],
				["builder", "Builder"],
			]),
			() => "XX",
			NOW,
		);
		expect(jobs.map((j) => [j.title, j.words])).toEqual([
			["trials", "Growth · 1 of 2 done"],
			["explain", "Builder · needs review · 6h"],
		]);
	});

	it("started: a task an agent made for what they asked in their own conversation counts as theirs", () => {
		const tasks = [
			task("round-3", { ownerAgentId: "builder", startedBy: "builder", threadId: "asked" }),
			task("week-view", { parentTaskId: "round-3", startedBy: "builder", threadId: "asked" }),
			task("elsewhere", { startedBy: "builder", threadId: "other" }),
		];
		const jobs = startedJobs(
			tasks,
			"finn",
			new Map([["builder", "Builder"]]),
			() => "XX",
			NOW,
			new Set(["asked"]),
		);
		expect(jobs.map((j) => j.title)).toEqual(["round-3"]);
	});
});

describe("what an agent is doing now", () => {
	const base = { paused: false, unwritten: false, running: [], asking: 0, nextRun: null, now: NOW };
	it.each([
		[{ paused: true }, "Paused. It takes no new work until you let it."],
		[{ unwritten: true }, "New. It has no instructions yet."],
		[
			{ running: [{ title: "Reminder email", startedAt: at(0.2) }] },
			"Working on “Reminder email”, 12 min in.",
		],
		[
			{ nextRun: { title: "Support themes, weekly", when: "Every Monday at 07:00" } },
			"Idle. Its next run is “Support themes, weekly”, every Monday at 07:00.",
		],
		[{ asking: 1 }, "Idle. It waits for an answer."],
	] as const)("%o", (over, words) => {
		expect(agentStand({ ...base, ...over })).toBe(words);
	});
});

describe("runnerButtonState", () => {
	it("returns null when no runner is present (browser mode)", () => {
		expect(runnerButtonState({ hasRunner: false, held: false, movedAway: false })).toBeNull();
	});

	it("returns 'move-here' when runner is present but not holding the agent", () => {
		expect(runnerButtonState({ hasRunner: true, held: false, movedAway: false })).toBe("move-here");
	});

	it("returns 'moved-away' when runner reports agent moved to another computer", () => {
		expect(runnerButtonState({ hasRunner: true, held: false, movedAway: true })).toBe("moved-away");
	});

	it("returns null when this runner already holds the agent", () => {
		expect(runnerButtonState({ hasRunner: true, held: true, movedAway: false })).toBeNull();
	});
});

describe("applyMoveHereResult", () => {
	it("null reply → not ok, problem uses agent name, button stays (runnerState not updated)", () => {
		expect(applyMoveHereResult(null, "Claude")).toStrictEqual({
			ok: false,
			problem: "Could not move Claude here. Try again.",
		});
	});

	it("held:false reply → not ok, problem uses agent name", () => {
		expect(applyMoveHereResult({ held: false, movedAway: false }, "Claude")).toStrictEqual({
			ok: false,
			problem: "Could not move Claude here. Try again.",
		});
	});

	it("held:true reply → ok, state carried through, no problem (error line cleared)", () => {
		const state = { held: true, movedAway: false };
		const r = applyMoveHereResult(state, "Claude");
		expect(r.ok).toBe(true);
		expect((r as { ok: true; state: typeof state }).state).toBe(state);
	});
});

describe("viewerMayTake", () => {
	const teamA = { id: "t-a", name: "Alpha", isGlobal: false, defaultRunnerId: null };
	const teamB = { id: "t-b", name: "Beta", isGlobal: false, defaultRunnerId: null };

	it("viewer owns the agent → true", () => {
		const agent = user("bot", { kind: "ai", ownerUserId: "viewer", teams: [teamA] });
		expect(viewerMayTake(agent, "viewer", [teamA])).toBe(true);
	});

	it("unowned agent in viewer's team → true", () => {
		const agent = user("bot", { kind: "ai", ownerUserId: null, teams: [teamA] });
		expect(viewerMayTake(agent, "viewer", [teamA])).toBe(true);
	});

	it("unowned agent in a different team → false", () => {
		const agent = user("bot", { kind: "ai", ownerUserId: null, teams: [teamB] });
		expect(viewerMayTake(agent, "viewer", [teamA])).toBe(false);
	});

	it("unowned agent with no teams → false", () => {
		const agent = user("bot", { kind: "ai", ownerUserId: null, teams: [] });
		expect(viewerMayTake(agent, "viewer", [teamA])).toBe(false);
	});

	it("agent owned by someone else → false", () => {
		const agent = user("bot", { kind: "ai", ownerUserId: "other", teams: [teamA] });
		expect(viewerMayTake(agent, "viewer", [teamA])).toBe(false);
	});
});

describe("agentAssignmentLine", () => {
	it("agent with owner and team", () => {
		const { who, where } = agentAssignmentLine("Finn", "Product");
		expect(who).toBe("Agent · works for Finn");
		expect(where).toBe("Team Product");
	});

	it("agent with owner but no team", () => {
		const { who, where } = agentAssignmentLine("Finn", null);
		expect(who).toBe("Agent · works for Finn");
		expect(where).toBe("In no team yet");
	});

	it("agent with team but no owner", () => {
		const { who, where } = agentAssignmentLine(null, "Product");
		expect(who).toBe("Agent · works for the Product team");
		expect(where).toBe("Team Product");
	});

	it("agent with no owner and no team shows the assign nudge", () => {
		const { who, where } = agentAssignmentLine(null, null);
		expect(who).toBe("Agent");
		expect(where).toBe("Not assigned to anyone. Assign it to a person or a team so it can run.");
	});
});

describe("defaultRunnerName", () => {
	it("returns the person's name when found", () => {
		const users = [{ id: "finn", name: "Finn" }];
		expect(defaultRunnerName("finn", users)).toBe("Finn");
	});

	it("returns null when the person is not in the list — never invents a name", () => {
		expect(defaultRunnerName("unknown", [{ id: "finn", name: "Finn" }])).toBeNull();
	});

	it("returns null when there is no default runner id", () => {
		expect(defaultRunnerName(null, [{ id: "finn", name: "Finn" }])).toBeNull();
		expect(defaultRunnerName(undefined, [{ id: "finn", name: "Finn" }])).toBeNull();
	});
});

describe("reportProblemUrl", () => {
	it("prefills the GitHub issue with the version, OS and where to find logs", () => {
		const url = new URL(reportProblemUrl("1.0.0-rc.7+alpha", "darwin"));
		expect(url.origin + url.pathname).toBe("https://github.com/idle-builders/hyperidle/issues/new");
		expect(url.searchParams.get("title")).toBe("Bug report");
		expect(url.searchParams.get("body")).toContain("**Version**: 1.0.0-rc.7+alpha\n**OS**: darwin");
		expect(url.searchParams.get("body")).toContain("Help → Open Logs Folder");
		expect(url.searchParams.has("labels")).toBe(false);
	});
});

const wf = (
	id: string,
	step: Partial<WorkflowStepView> = {},
	w: Partial<WorkflowView> = {},
): WorkflowView => ({
	id,
	teamId: "t-product",
	name: id,
	paused: false,
	steps: [
		{
			id: `${id}-1`,
			who: { type: "agent", agentId: "growth" },
			event: null,
			filter: null,
			schedule: null,
			nextRunAt: null,
			prompt: "",
			documentId: null,
			...step,
		},
	],
	...w,
});

describe("startRowsForAgent", () => {
	it("always leads with the two fixed rows, then the steps the agent does", () => {
		const rows = startRowsForAgent("Growth", "growth", [
			wf("weekly-themes", { schedule: "0 7 * * 1" }, { name: "Support themes, weekly" }),
			wf(
				"task-done",
				{ event: "task.changed", filter: { state: "done" } },
				{ name: "Post-task retro" },
			),
		]);
		expect(rows[0]).toMatchObject({ what: "Someone mentions @Growth", fixed: true });
		expect(rows[1]).toMatchObject({ what: "A task is handed to it", fixed: true });
		expect(rows[2]).toMatchObject({
			id: "weekly-themes",
			what: cronWords("0 7 * * 1"),
			why: "it starts “Support themes, weekly”",
		});
		expect(rows[3]).toMatchObject({ id: "task-done", what: "A task is done" });
	});

	it("fixed rows are always present even with no workflows", () => {
		const rows = startRowsForAgent("Builder", "builder", []);
		expect(rows).toHaveLength(2);
		expect(rows.every((r) => r.fixed)).toBe(true);
	});

	it("paused flag is carried from the workflow", () => {
		const rows = startRowsForAgent("Growth", "growth", [wf("wf-1", {}, { paused: true })]);
		expect(rows[2]?.paused).toBe(true);
	});
});

describe("workflowWhen", () => {
	const steps = [{ id: "s1" }, { id: "s2" }];
	it.each([
		["a schedule", { event: null, filter: null, schedule: "0 9 * * 1" }, "Every Monday at 09:00"],
		["by hand", { event: null, filter: null, schedule: null }, ""],
		[
			"an earlier step landing in a state",
			{
				event: "task.changed" as const,
				filter: { step: "s1", state: "done" as const },
				schedule: null,
			},
			"Step 1 is done",
		],
		[
			"a later step being stopped",
			{
				event: "task.changed" as const,
				filter: { step: "s2", state: "killed" as const },
				schedule: null,
			},
			"Step 2 is stopped",
		],
		[
			"any change to a step's task",
			{ event: "task.changed" as const, filter: { step: "s2" }, schedule: null },
			"Step 2 changes",
		],
	])("says when a step starts: %s", (_, step, words) => {
		expect(workflowWhen(step, steps)).toBe(words);
	});
});

describe("nextRunFromWorkflows", () => {
	const SOON = new Date(Date.now() + 60_000).toISOString();
	const LATER = new Date(Date.now() + 3_600_000).toISOString();

	it("returns null when there are no scheduled steps", () => {
		expect(nextRunFromWorkflows([], "growth")).toBeNull();
		expect(
			nextRunFromWorkflows([wf("event-only", { event: "task.changed" })], "growth"),
		).toBeNull();
	});

	it("returns null for a paused scheduled workflow", () => {
		expect(
			nextRunFromWorkflows(
				[wf("paused", { schedule: "0 7 * * 1", nextRunAt: SOON }, { paused: true })],
				"growth",
			),
		).toBeNull();
	});

	it("picks the soonest non-paused scheduled step", () => {
		const result = nextRunFromWorkflows(
			[
				wf("later", { schedule: "0 7 * * 1", nextRunAt: LATER }, { name: "Weekly review" }),
				wf("soon", { schedule: "0 8 * * *", nextRunAt: SOON }, { name: "Daily check" }),
			],
			"growth",
		);
		expect(result?.title).toBe("Daily check");
		expect(result?.when).toMatch(/^in \d+ minute/);
	});
});

describe("EVENT_CHOICES", () => {
	it("includes 'A task is done' with a done filter", () => {
		const task = EVENT_CHOICES.find((c) => c.about === "A task");
		const done = task?.does.find((d) => d.words === "is done");
		expect(done).toBeDefined();
		expect(done?.event).toBe("task.changed");
		expect(done?.filter).toEqual({ state: "done" });
	});

	it("'is created' and 'changes' have no filter", () => {
		const task = EVENT_CHOICES.find((c) => c.about === "A task");
		expect(task?.does.find((d) => d.words === "is created")?.filter).toBeUndefined();
		expect(task?.does.find((d) => d.words === "changes")?.filter).toBeUndefined();
	});
});
