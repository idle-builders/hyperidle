import type {
	FollowEventName,
	FollowView,
	Task,
	TaskState,
	ThreadListRow,
	UserRow,
	WorkflowStepView,
	WorkflowView,
} from "@hyperidle/domain-model";
import { NEED_WORDS, PAUSE_WORDS } from "./sidebar-lists";

/**
 * The people pages, worked out from what the server says: who is in a team, what waits on someone,
 * what they are doing now, and the words for how they are set up.
 */

/** A line in a box: what it is, and a few words about it. */
export interface Pair {
	what: string;
	why: string;
	/** Built in: it cannot be switched off. */
	fixed?: boolean;
}

/** A row in someone's list: a task, a review or a question, opening its page. */
export interface Job {
	id: string;
	title: string;
	words: string;
	mark: "run" | "open" | "done";
	needs?: "input" | "review";
	/** Whose initials mark a running row. */
	by?: string;
	href: string;
}

const MINUTE = 60_000;
const DAY = 24 * 60 * MINUTE;
const DAYS = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

const live = (u: UserRow): boolean => u.status !== "retired";
const inTeam = (u: UserRow, teamId: string): boolean => u.teams.some((t) => t.id === teamId);

/** "A", "A and B", "A, B and C". */
export function joinWords(words: readonly string[]): string {
	return words.length > 1
		? `${words.slice(0, -1).join(", ")} and ${words[words.length - 1]}`
		: (words[0] ?? "");
}

/** "3 July". */
export function sinceWords(iso: string): string {
	return new Date(iso).toLocaleDateString("en-GB", { day: "numeric", month: "long" });
}

/** "6h", "12 min", "2 days" — how long something has been as it is. */
export function forWords(iso: string, now: number): string {
	const ms = Math.max(0, now - Date.parse(iso));
	if (ms < 60 * MINUTE) return `${Math.max(1, Math.round(ms / MINUTE))} min`;
	if (ms < DAY) return `${Math.round(ms / (60 * MINUTE))}h`;
	const days = Math.round(ms / DAY);
	return days === 1 ? "1 day" : `${days} days`;
}

/** The people in a team, each with the agents that work for them in it. */
export function crewOf(
	users: readonly UserRow[],
	teamId: string,
	you: string,
): { crews: { person: UserRow; agents: UserRow[] }[]; wholeTeam: UserRow[] } {
	const here = users.filter(live);
	const people = here
		.filter((u) => u.kind === "human" && inTeam(u, teamId))
		.sort((a, b) => Number(a.id === you) - Number(b.id === you) || a.name.localeCompare(b.name));
	const agents = here.filter((u) => u.kind === "ai" && !u.run && inTeam(u, teamId));
	return {
		crews: people.map((person) => ({
			person,
			agents: agents.filter((a) => a.ownerUserId === person.id),
		})),
		wholeTeam: agents.filter((a) => a.ownerUserId === null),
	};
}

/** "1 person and 2 agents". */
export function countWords(people: number, agents: number): string {
	return `${people} ${people === 1 ? "person" : "people"} and ${agents} ${agents === 1 ? "agent" : "agents"}`;
}

const pad = (n: string): string => n.padStart(2, "0");

/** A schedule in words: "Every Monday at 07:00", "Every day at 08:00", "Every month on the 1st at 08:00". */
export function cronWords(schedule: string): string {
	const [minute, hour, dayOfMonth, month, dayOfWeek] = schedule.trim().split(/\s+/);
	const simple = (s: string | undefined) => s !== undefined && /^\d+$/.test(s);
	if (!(simple(minute) && simple(hour)) || month !== "*") return schedule;
	const at = `${pad(hour ?? "")}:${pad(minute ?? "")}`;
	if (dayOfMonth === "*" && dayOfWeek === "*") return `Every day at ${at}`;
	if (dayOfMonth === "*" && simple(dayOfWeek))
		return `Every ${DAYS[Number(dayOfWeek) % 7]} at ${at}`;
	if (simple(dayOfMonth) && dayOfWeek === "*") return `Every month on day ${dayOfMonth} at ${at}`;
	return schedule;
}

export type Often = "day" | "week" | "month";

/** What the "At a time" row in the reasons dialog says, as a schedule. The month form starts on its 1st. */
export function cronOf(often: Often, day: string, time: string): string {
	const [h = "8", m = "0"] = time.split(":");
	const at = `${Number(m)} ${Number(h)}`;
	if (often === "day") return `${at} * * *`;
	if (often === "month") return `${at} 1 * *`;
	return `${at} * * ${Math.max(0, DAYS.indexOf(day))}`;
}

/** What a follow event is about, in the words a person uses. */
export const EVENT_WORDS: Record<FollowEventName, string> = {
	"task.created": "A task is created",
	"task.changed": "A task changes",
	"thread.created": "A thread starts",
	"thread.message": "A thread gets a message",
	"thread.changed": "A thread changes",
	"document.created": "A document is created",
	"document.changed": "A document changes",
	"user.created": "Someone joins the team",
	"user.changed": "Someone's set-up changes",
	"review.raised_for_me": "A review is raised for me",
	"mention.of_me": "Someone mentions me",
	"started.done_or_stuck": "A task I started is done or stuck",
	"followed.changed": "Something I follow changes",
};

/** The things that can happen, as the reasons dialog offers them: what, then each way it can happen. */
export const EVENT_CHOICES: readonly {
	about: string;
	does: readonly { words: string; event: FollowEventName; filter?: { state: string } }[];
}[] = [
	{
		about: "A task",
		does: [
			{ words: "is created", event: "task.created" },
			{ words: "changes", event: "task.changed" },
			{ words: "is done", event: "task.changed", filter: { state: "done" } },
		],
	},
	{
		about: "A thread",
		does: [
			{ words: "starts", event: "thread.created" },
			{ words: "gets a message", event: "thread.message" },
		],
	},
	{
		about: "A document",
		does: [
			{ words: "is created", event: "document.created" },
			{ words: "changes", event: "document.changed" },
		],
	},
	{ about: "Someone", does: [{ words: "joins the team", event: "user.created" }] },
];

/** What a follow event is, in words. */
export function reasonWords(sub: Pick<FollowView, "event">): string {
	return sub.event ? EVENT_WORDS[sub.event] : "";
}

/** The reasons an agent starts working: the two it always has, then its own, each with what it does. */
export function startRows(
	name: string,
	subs: readonly FollowView[],
): (Pair & { id?: string; paused?: boolean })[] {
	return [
		{ what: `Someone mentions @${name}`, why: "it joins that thread", fixed: true },
		{ what: "A task is handed to it", why: "it starts when a session is free", fixed: true },
		...subs
			.filter((s) => s.objectId === null)
			.map((s) => ({
				id: s.id,
				what: reasonWords(s),
				why: "it starts with no document to read",
				paused: s.paused,
			})),
	];
}

/** When a step starts, in words; empty for by hand. */
export function workflowWhen(
	step: Pick<WorkflowStepView, "event" | "filter" | "schedule">,
	steps: readonly Pick<WorkflowStepView, "id">[] = [],
): string {
	if (step.schedule) return cronWords(step.schedule);
	if (!step.event) return "";
	const after = step.filter?.step;
	if (after !== undefined) {
		const n = steps.findIndex((s) => s.id === after) + 1;
		const which = n > 0 ? `Step ${n}` : "An earlier step";
		return step.filter?.state
			? `${which} is ${STATE_WORDS[step.filter.state]}`
			: `${which} changes`;
	}
	if (step.event === "task.changed" && step.filter?.state)
		return `A task is ${STATE_WORDS[step.filter.state]}`;
	return EVENT_WORDS[step.event];
}

/** A task state as the end of "Step 2 is …". */
export const STATE_WORDS: Record<TaskState, string> = {
	proposed: "proposed",
	accepted: "accepted",
	hold: "on hold",
	in_progress: "under way",
	blocked: "blocked",
	review: "in review",
	done: "done",
	killed: "stopped",
};

/** The steps an agent does, each with its workflow. */
function agentSteps(
	workflows: readonly WorkflowView[],
	agentId: string,
): { wf: WorkflowView; step: WorkflowStepView }[] {
	return workflows.flatMap((wf) =>
		wf.steps
			.filter((s) => s.who.type === "agent" && s.who.agentId === agentId)
			.map((step) => ({ wf, step })),
	);
}

/** The reasons an agent starts, computed from the workflow steps it does. */
export function startRowsForAgent(
	name: string,
	agentId: string,
	workflows: readonly WorkflowView[],
): (Pair & { id?: string; paused?: boolean })[] {
	return [
		{ what: `Someone mentions @${name}`, why: "it joins that thread", fixed: true },
		{ what: "A task is handed to it", why: "it starts when a session is free", fixed: true },
		...agentSteps(workflows, agentId).map(({ wf, step }) => ({
			id: wf.id,
			what: workflowWhen(step, wf.steps) || "By hand",
			why: `it starts “${wf.name}”`,
			paused: wf.paused,
		})),
	];
}

/** The soonest scheduled step this agent does; null when none. */
export function nextRunFromWorkflows(
	workflows: readonly WorkflowView[],
	agentId: string,
): { title: string; when: string } | null {
	const due = agentSteps(workflows, agentId)
		.filter(({ wf, step }) => step.schedule !== null && step.nextRunAt !== null && !wf.paused)
		.sort((a, b) => (a.step.nextRunAt ?? "").localeCompare(b.step.nextRunAt ?? ""));
	const first = due[0];
	const nextRunAt = first?.step.nextRunAt;
	if (!(first && nextRunAt)) return null;
	const ms = new Date(nextRunAt).getTime() - Date.now();
	const mins = Math.round(ms / 60_000);
	const when =
		mins < 1
			? "now"
			: mins < 60
				? `in ${mins} minute${mins === 1 ? "" : "s"}`
				: mins < 1440
					? `in ${Math.round(mins / 60)} hour${Math.round(mins / 60) === 1 ? "" : "s"}`
					: `in ${Math.round(mins / 1440)} day${Math.round(mins / 1440) === 1 ? "" : "s"}`;
	return { title: first.wf.name, when };
}

/** How a task reads in someone's list: waiting on a person, paused, or how far it is. */
function taskWords(t: Task, now: number): string {
	if (t.paused) return PAUSE_WORDS[t.paused];
	if (t.need) return `${NEED_WORDS[t.need]} · ${forWords(t.updatedAt, now)}`;
	if (t.state === "proposed" || t.state === "accepted" || t.state === "hold") return "Waits";
	if (t.state === "in_progress") return "Under way";
	return t.state === "done" ? "Done" : "Stopped";
}

const needOf = (t: Task): "input" | "review" | undefined =>
	t.need === "review" ? "review" : t.need ? "input" : undefined;

/** Where a task opens: its root's page, with the part picked. */
export function taskHref(t: Task, byId: ReadonlyMap<string, Task>): string {
	let root = t;
	for (let up = byId.get(root.parentTaskId ?? ""); up; up = byId.get(up.parentTaskId ?? ""))
		root = up;
	return root.id === t.id ? `/work/${t.id}` : `/work/${root.id}?part=${encodeURIComponent(t.id)}`;
}

const open = (t: Task): boolean => t.state !== "done" && t.state !== "killed";
const isToday = (iso: string | null, now: number): boolean =>
	iso !== null && new Date(iso).toDateString() === new Date(now).toDateString();

/** An agent's own tasks not finished, needs-input ones first; and how many it finished today. */
export function agentJobs(
	tasks: readonly Task[],
	agentId: string,
	initialsOf: string,
	now: number,
): { on: Job[]; doneToday: number } {
	const byId = new Map(tasks.map((t) => [t.id, t]));
	const mine = tasks.filter((t) => t.ownerAgentId === agentId);
	// A parent is only a list of its parts here; the parts are the work.
	const parents = new Set(mine.map((t) => t.parentTaskId));
	const on = mine
		.filter((t) => open(t) && !parents.has(t.id))
		.map((t): Job & { rank: number } => {
			const needs = needOf(t);
			return {
				id: t.id,
				title: t.title,
				words: taskWords(t, now),
				mark: "open",
				...(needs ? { needs } : {}),
				href: taskHref(t, byId),
				by: initialsOf,
				rank: needs ? 0 : 1,
			};
		})
		.sort((a, b) => a.rank - b.rank)
		.map(({ rank: _, ...job }) => job);
	return {
		on,
		doneToday: mine.filter((t) => t.state === "done" && isToday(t.completedAt, now)).length,
	};
}

/** What waits on someone: the conversations with a question or a review for them. */
export function waitingJobs(threads: readonly ThreadListRow[], now: number): Job[] {
	return threads
		.filter((t) => t.need !== null)
		.map((t) => ({
			id: t.id,
			title: t.computedTitle,
			words: `${t.need === "review" ? "Review" : t.need === "stuck" ? "Question · an agent waits" : "Question"} · ${forWords(t.lastActiveAt, now)}`,
			mark: "open" as const,
			needs: t.need === "review" ? ("review" as const) : ("input" as const),
			href: `/conversations/${t.id}`,
		}));
}

/** The tasks someone started and that are not finished, with whose they are and how each stands. */
export function startedJobs(
	tasks: readonly Task[],
	personId: string,
	firstNames: ReadonlyMap<string, string>,
	initialsOf: (id: string) => string,
	now: number,
	/** Conversations they started: a task an agent made there is what they asked for. */
	askedIn: ReadonlySet<string> = new Set(),
): Job[] {
	const byId = new Map(tasks.map((t) => [t.id, t]));
	const theirs = (t: Task | undefined) =>
		t !== undefined && (t.startedBy === personId || askedIn.has(t.threadId));
	const kids = new Map<string, Task[]>();
	for (const t of tasks)
		if (t.parentTaskId) kids.set(t.parentTaskId, [...(kids.get(t.parentTaskId) ?? []), t]);
	const leaves = (t: Task): Task[] => {
		const under = kids.get(t.id) ?? [];
		return under.length === 0 ? [t] : under.flatMap(leaves);
	};
	return tasks
		.filter((t) => theirs(t) && open(t) && !theirs(byId.get(t.parentTaskId ?? "")))
		.map((t) => {
			const parts = kids.has(t.id) ? leaves(t) : [];
			const done = parts.filter((p) => p.state === "done").length;
			const needs = needOf(t);
			const how =
				parts.length > 0 && !t.need && !t.paused
					? `${done} of ${parts.length} done`
					: taskWords(t, now).toLowerCase();
			const owner = firstNames.get(t.ownerAgentId ?? "") ?? "Nobody";
			return {
				id: t.id,
				title: t.title,
				words: `${owner} · ${how}`,
				mark: "open" as const,
				...(needs ? { needs } : {}),
				by: initialsOf(t.ownerAgentId ?? ""),
				href: taskHref(t, byId),
			};
		});
}

/** What an agent is doing now, in one line. */
export function agentStand(input: {
	paused: boolean;
	unwritten: boolean;
	running: readonly { title: string; startedAt: string }[];
	asking: number;
	/** Its next scheduled run: what it does, and when, in words. */
	nextRun: { title: string; when: string } | null;
	now: number;
}): string {
	if (input.paused) return "Paused. It takes no new work until you let it.";
	if (input.unwritten) return "New. It has no instructions yet.";
	const [first, ...more] = input.running;
	if (first)
		return `Working on “${first.title}”, ${forWords(first.startedAt, input.now)} in${more.length > 0 ? `, and ${more.length} more` : ""}.`;
	const next = input.nextRun
		? ` Its next run is “${input.nextRun.title}”, ${input.nextRun.when.charAt(0).toLowerCase()}${input.nextRun.when.slice(1)}.`
		: "";
	if (input.asking > 0)
		return `Idle. It waits for ${input.asking === 1 ? "an answer" : `${input.asking} answers`}.${next}`;
	return `Idle.${next}`;
}

/** What waits on a person, in one line. */
export function personStand(waiting: readonly Job[], you: boolean): string {
	const reviews = waiting.filter((j) => j.needs === "review").length;
	const questions = waiting.length - reviews;
	const parts = [
		reviews > 0 ? `${reviews === 1 ? "One review" : `${reviews} reviews`}` : null,
		questions > 0 ? `${questions === 1 ? "one question" : `${questions} questions`}` : null,
	].filter((p) => p !== null);
	if (parts.length === 0) return you ? "Nothing waits for you." : "Nothing waits for them.";
	const what = joinWords(parts);
	const wait = waiting.length === 1 ? "waits" : "wait";
	return `${what.charAt(0).toUpperCase()}${what.slice(1)} ${wait} for ${you ? "you" : "them"}.`;
}

/**
 * Whether the viewer may ask the runner to take this agent — the same rule
 * as the server's key guard: the viewer owns the agent, or the agent is
 * unowned and shares at least one team with the viewer. An agent with no
 * owner and no teams runs nowhere.
 */
export function viewerMayTake(
	agent: UserRow,
	viewerId: string,
	viewerTeams: readonly { id: string; name: string }[],
): boolean {
	if (agent.ownerUserId === viewerId) return true;
	if (agent.ownerUserId !== null) return false;
	if (agent.teams.length === 0) return false;
	const viewerTeamIds = new Set(viewerTeams.map((t) => t.id));
	return agent.teams.some((t) => viewerTeamIds.has(t.id));
}

/**
 * Whether the Move-here button should show on an agent's page.
 * Returns "move-here" when the runner is present but doesn't hold this agent,
 * "moved-away" when the runner reports the agent has moved to another computer,
 * or null when neither state applies (browser mode or already held here).
 */
export function runnerButtonState(opts: {
	hasRunner: boolean;
	held: boolean;
	movedAway: boolean;
}): "move-here" | "moved-away" | null {
	if (!opts.hasRunner) return null;
	if (opts.held) return null;
	if (opts.movedAway) return "moved-away";
	return "move-here";
}

/** A plugin's name as a person reads it: "team-habits" is "Team habits". */
export function pluginName(name: string): string {
	const words = name.replace(/[-_]+/g, " ").trim();
	return words.charAt(0).toUpperCase() + words.slice(1);
}

export type RunnerHeldState = { held: boolean; movedAway: boolean };

/**
 * Maps the raw moveHere reply to a state update or an error message.
 * Returns `{ ok: true, state }` on a successful hold, or `{ ok: false, problem }` to show inline.
 * Does NOT update runnerState on failure — the button stays visible.
 */
export function applyMoveHereResult(
	result: RunnerHeldState | null | undefined,
	agentName: string,
): { ok: true; state: RunnerHeldState } | { ok: false; problem: string } {
	if (result?.held === true) {
		return { ok: true, state: result };
	}
	return { ok: false, problem: `Could not move ${agentName} here. Try again.` };
}

/**
 * The two assignment facts for an agent's info box.
 * An agent with no owner and no team is unassigned and cannot run;
 * the second fact carries the nudge to assign it.
 */
export function agentAssignmentLine(
	ownerName: string | null,
	homeName: string | null,
): { who: string; where: string } {
	if (!(ownerName || homeName))
		return {
			who: "Agent",
			where: "Not assigned to anyone. Assign it to a person or a team so it can run.",
		};
	return {
		who: `Agent · works for ${ownerName ?? `the ${homeName} team`}`,
		where: homeName ? `Team ${homeName}` : "In no team yet",
	};
}

/**
 * The name of a team's default runner to show in the info box, or null when
 * either there is no default runner or the person cannot be found in the list.
 * Never returns an invented fallback.
 */
export function defaultRunnerName(
	defaultRunnerId: string | null | undefined,
	users: readonly { id: string; name: string }[],
): string | null {
	if (!defaultRunnerId) return null;
	return users.find((u) => u.id === defaultRunnerId)?.name ?? null;
}

const GITHUB_ISSUES_URL = "https://github.com/idle-builders/hyperidle/issues/new";

/** Prefilled GitHub issue URL for a bug report. Version and platform are included so the reporter does not have to look them up. */
export function reportProblemUrl(version: string, platform: string): string {
	const body = [
		`**Version**: ${version}`,
		`**OS**: ${platform}`,
		"",
		"**What happened**:",
		"",
		"**Steps to reproduce**:",
		"",
		"**Logs**: attach relevant logs from Help → Open Logs Folder in the desktop app",
	].join("\n");
	const params = new URLSearchParams({ title: "Bug report", body });
	return `${GITHUB_ISSUES_URL}?${params.toString()}`;
}
