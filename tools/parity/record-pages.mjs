// Records what the old app's people, plugin and workflow page rules answer for many made-up inputs,
// into applications/native/src/page_words_cases.json:
//   <old checkout>/node_modules/.bin/tsx tools/parity/record-pages.mjs <old checkout>
// The zone of a date is set per case; the file keeps the offset so Rust can tell the same time.
import * as fs from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";

if (!process.argv[2]) throw new Error("Expected the old checkout");
const src = path.join(path.resolve(process.argv[2]), "layers/core-ui/src");
const load = (file) => import(pathToFileURL(path.join(src, file)).href);
const people = await load("people-page.ts");
const plugin = await load("plugin-page.ts");
const flows = await load("workflow-page.ts");
const sidebar = await load("sidebar-lists.ts");
const { agentStateLabel } = await load("agent-state-label.ts");

const NOW = Date.parse("2026-10-21T12:00:00.000Z");
const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const iso = (msAgo) => new Date(NOW - msAgo).toISOString();

// The same draws every run.
let seed = 7;
const draw = (n) => {
	seed = (seed * 48271) % 2147483647;
	return seed % n;
};
const pick = (list) => list[draw(list.length)];
const some = (n, make) => Array.from({ length: n }, (_, i) => make(i));

const cases = [];
/** Records `run(input)`; `input` is what Rust is given. */
const add = (fn, input, run) => cases.push({ fn, in: input, out: run(input) ?? null });

const NAMES = [
	"Ada", "ada", "Émile", "Emile Stone", "Zoë", "Zoe", "Åsa Berg", "Oskar", "O'Neil",
	"ß Straße", "İlke", "𐐨ta", "Ana Maria Ruiz", "  ", "Ümit", "bo", "Bo",
];
const WORDS = [..."abcdefgh", "ß", "é", "-", "_", " ", "\t", "\u00a0", "𐐨", "İ", "\ufeff", "Ö", "1"];
const junk = () => some(draw(9), () => pick(WORDS)).join("");

// Words and counts.
for (let n = 0; n < 6; n++) add("joinWords", { words: some(n, (i) => `w${i}`) }, (i) => people.joinWords(i.words));
for (const people_ of [0, 1, 2, 11])
	for (const agents of [0, 1, 2, 30])
		add("countWords", { people: people_, agents }, (i) => people.countWords(i.people, i.agents));

// Ages and dates, in a few zones.
const ZONES = ["UTC", "Europe/Zurich", "Etc/GMT-14", "Etc/GMT+11", "Asia/Kolkata"];
const AGES = [
	-DAY, -1, 0, 1, 29_999, 30_000, 89_999, 90_000, 59 * 60_000 + 29_999, 59 * 60_000 + 30_000,
	HOUR, 1.5 * HOUR, 23.5 * HOUR - 1, 23.5 * HOUR, DAY, 1.5 * DAY - 1, 1.5 * DAY, 2 * DAY,
	4 * DAY, 5 * DAY, 6 * DAY, 7 * DAY, 10 * DAY, 11 * DAY, 14 * DAY, 59 * DAY, 60 * DAY, 63 * DAY, 400 * DAY,
];
for (const ms of AGES) add("forWords", { at: iso(ms), now: NOW }, (i) => people.forWords(i.at, i.now));
for (const ms of AGES) add("agoWords", { at: iso(ms), now: NOW, offset: 0 }, (i) => plugin.agoWords(i.at, i.now));
for (const zone of ZONES) {
	process.env.TZ = zone;
	for (const at of [
		"2026-01-01T00:00:00.000Z", "2025-12-31T23:30:00.000Z", "2026-02-28T13:00:00.000Z",
		"2028-02-29T10:30:00.000Z", "2026-03-29T00:59:59.000Z", "2026-10-25T23:00:00.000Z",
		"2026-09-30T22:00:00.000Z", "2026-07-15T12:00:00.000Z",
	]) {
		add("sinceWords", { at, offset: -new Date(at).getTimezoneOffset() * 60 }, (i) => people.sinceWords(i.at));
	}
}
process.env.TZ = "UTC";

// Schedules.
const SCHEDULES = [
	"0 7 * * 1", "30 16 * * 5", "0 8 * * *", "0 8 1 * *", "*/5 * * * *", "0 8 * * 7", "0 8 * * 0",
	"0 8 * * 9", "  5   9 * * 3  ", "007 09 * * 1", "0\t8\n* * *", "0\u00a08 * * *", "", "   ",
	"0 8", "0 8 *", "0 8 * *", "0 8 * 2 *", "0 8 5 * 1", "0 8 * * MON", "0 8 1-5 * *",
	"0 8 31 * *", "0,30 8 * * *", "0 8 * * 1 2027", "a b * * *", "0 8 * * 1-5", "٠ 8 * * *",
];
for (const schedule of SCHEDULES)
	add("cronWords", { schedule }, (i) => people.cronWords(i.schedule));
const ODD_TIMES = [
	"8", "8:5", "25:99", "007:09", ":30", "8:", ":", "abc", "8:xx", " 9 : 5 ", "1.5:2", "-1:0",
	"+5:6", "1e1:2", "0x10:0", "Infinity:1", ".5:5.", "08h00", "8.30",
];
for (const often of ["day", "week", "month"])
	for (const day of ["Monday", "Sunday", "Saturday", "Thursday", "Someday"])
		for (const time of ["08:00", "07:05", "23:59", "00:00", "9", "", "10:30:45", ...ODD_TIMES])
			add("cronOf", { often, day, time }, (i) => people.cronOf(i.often, i.day, i.time));

const EVENTS = Object.keys(people.EVENT_WORDS);
for (const event of [...EVENTS, null]) add("reasonWords", { event }, (i) => people.reasonWords(i));
add("eventChoices", {}, () => people.EVENT_CHOICES);

// Workflows.
const STATES = Object.keys(people.STATE_WORDS);
const who = () =>
	pick([
		{ type: "program", program: pick(["claude", "codex", "CLAUDE", "gemini"]) },
		{ type: "agent", agentId: pick(["a1", "a2", "gone"]) },
		{ type: "person", userId: pick(["p1", "p2", "gone"]) },
	]);
const step = (id, over = {}) => {
	const kind = draw(5);
	const filter = {
		...(draw(2) ? { step: pick(["s1", "s2", "s3", "zzz"]) } : {}),
		...(draw(2) ? { state: pick(STATES) } : {}),
		...(draw(5) === 0 ? { objectId: pick(["obj-1", ""]) } : {}),
	};
	return {
		id,
		who: who(),
		event: kind > 1 ? pick(EVENTS) : kind === 1 ? "task.changed" : null,
		filter: kind > 0 && draw(3) ? filter : null,
		schedule: kind === 0 && draw(2) ? pick(SCHEDULES.slice(0, 9)) : null,
		nextRunAt: null,
		prompt: "",
		documentId: null,
		...over,
	};
};
const NAMED = [["p1", "Finn Berg"], ["p2", "Maya"], ["a1", "Builder"], ["a2", "Émile"]];
for (let n = 0; n < 30; n++) {
	const steps = some(1 + draw(4), (i) => step(`s${i + 1}`));
	add("workflowRows", { steps, names: NAMED }, () => {
		const names = new Map(NAMED);
		return {
			when: steps.map((s) => people.workflowWhen(s, steps)),
			alone: steps.map((s) => people.workflowWhen(s)),
			starts: steps.map((s) => flows.startsWords(s, steps)),
			loops: steps.map((_, i) => flows.loopWords(steps, i)),
			line: flows.stepsLine(steps, names),
			who: steps.map((s) => flows.whoName(s.who, names)),
		};
	});
}
add("workflowExamples", { team: "t1", you: "me" }, (i) => {
	let n = 0;
	return flows.workflowExamples(i.team, i.you, () => `id-${++n}`);
});

// Plugin names.
const PLUGIN_NAMES = [
	"team-habits", "team_habits", "--x--", "a__--b", "", " ", "ß-tools", "éclair", "𐐨-x",
	"İ-y", "ALL_CAPS", "\ufeffpad-", "x\u00a0y", "1-up", ...some(30, junk),
];
for (const name of PLUGIN_NAMES) add("pluginName", { name }, (i) => people.pluginName(i.name));

// Plugins.
const TEAMS = [
	{ id: "t1", name: "Product" },
	{ id: "t2", name: "Support" },
];
const users = [
	{ id: "me", kind: "human", name: "Sam Ray", teams: [TEAMS[0]], what: null, run: false },
	{ id: "p1", kind: "human", name: "Finn Berg", teams: [TEAMS[1]], what: null, run: false },
	{ id: "r1", kind: "ai", name: "Claude for Finn", teams: [], what: null, run: true },
	{ id: "a1", kind: "ai", name: "Facilitation", teams: TEAMS, what: "Keeps notes.", run: false },
	{ id: "a2", kind: "ai", name: "Ops", teams: [], what: null, run: false },
];
const KINDS = [["agent", null], ["document", "agent_file"], ["document", "skill"], ["document", "prompt"], ["document", null], ["workflow", null], ["mcp_server", null]];
const contribution = (i) => {
	const [kind, slot] = pick(KINDS);
	const changed = draw(3) === 0;
	return {
		key: `k${i}`,
		manifestKey: `k${i}`,
		kind,
		slot,
		entityId: kind === "agent" ? pick(["a1", "a2", "a3"]) : `e${i}`,
		label: kind === "agent" ? pick(["Facilitation", "Ops", "Émile"]) : `Part ${i}`,
		agentId: draw(2) ? pick(["a1", "a2", "a3"]) : null,
		detachedAt: changed ? iso(draw(90) * DAY + draw(3) * HOUR) : null,
		detachedBy: changed ? pick(["me", "p1", "r1", "gone", null]) : null,
	};
};
const listing = (i) => {
	const base = {
		id: `pl-${i}`,
		name: pick(["team-habits", "roles", "q_a"]),
		version: "1.0.0",
		description: draw(2) ? "Keeps things." : null,
	};
	if (draw(4) === 0)
		return {
			...base,
			state: "available",
			adds: some(draw(5), (n) => {
				const [kind, slot] = pick(KINDS);
				return { kind, slot, label: kind === "agent" ? pick(["Ops", "QA"]) : `Add ${n}`, agent: draw(2) ? pick(["Ops", "QA"]) : null, what: draw(2) ? "Does it." : null };
			}),
		};
	const kind = pick(["bundled", "git", "zip", "folder"]);
	const address = kind === "git"
		? pick(["https://github.com/northwind/notes.git", "git+ssh://host/x", "host/y.git", "https://a.git.io/z"])
		: kind === "zip"
			? pick(["/downloads/notes.zip", "C:\\zips\\n.zip", "bare.zip", "/trailing/"])
			: "/plugins/team-habits";
	return {
		...base,
		state: pick(["enabled", "disabled"]),
		scope: { kind: "team", teamId: pick(["t1", "t2", "gone"]) },
		source: { kind, address, found: draw(3) !== 0 },
		installedBy: pick(["me", "p1", "r1", "gone", null]),
		installedAt: iso(draw(400) * DAY),
		updatedAt: iso(0),
		disabledAt: null,
		contributions: some(draw(9), contribution),
	};
};
for (let n = 0; n < 30; n++) {
	const plug = listing(n);
	const team = pick([null, TEAMS[0], { id: "t9", name: "Sales" }]);
	add("plugin", { listing: plug, users, you: "me", team, now: NOW, offset: 0 }, () => ({
		page: plugin.pluginPage(plug, { users, you: "me", team, now: NOW }),
		line: plugin.pluginLine(plug),
	}));
}

// Teams: order of people.
for (let n = 0; n < 25; n++) {
	const list = some(3 + draw(10), (i) => {
		const ai = draw(2) === 0;
		return {
			id: `u${i}`,
			kind: ai ? "ai" : "human",
			name: pick(NAMES),
			status: pick(["active", "active", "inactive", "retired"]),
			run: ai && draw(5) === 0,
			ownerUserId: ai ? pick([null, "u0", "u1", "u2", "u3"]) : null,
			teams: draw(4) ? [TEAMS[0]] : [TEAMS[1]],
		};
	});
	const you = pick(["u0", "u1", "u2"]);
	add("crewOf", { users: list, team: "t1", you }, () => {
		const { crews, wholeTeam } = people.crewOf(list, "t1", you);
		return {
			crews: crews.map((c) => [c.person.id, c.agents.map((a) => a.id)]),
			wholeTeam: wholeTeam.map((a) => a.id),
		};
	});
}

// Tasks and what waits.
const task = (i, ids) => ({
	id: `k${i}`,
	title: pick(["Wire it", "Émile's card", "", "Trial"]),
	parentTaskId: draw(2) && i > 0 ? pick(ids.slice(0, i)) : pick([null, null, "gone"]),
	ownerAgentId: pick(["a1", "a2", null, "who"]),
	startedBy: pick(["me", "p1", "a1", null]),
	threadId: pick(["asked", "other", "x"]),
	state: pick(["proposed", "accepted", "hold", "in_progress", "blocked", "review", "done", "killed"]),
	paused: draw(6) === 0 ? pick(["hold", "stopped"]) : null,
	need: draw(4) === 0 ? pick(["stuck", "input", "review"]) : null,
	updatedAt: iso(draw(5000) * 60_000),
	completedAt: draw(3) === 0 ? null : iso(draw(60) * HOUR),
});
for (let n = 0; n < 16; n++) {
	const count = 2 + draw(12);
	const ids = some(count, (i) => `k${i}`);
	const tasks = some(count, (i) => task(i, ids));
	const job = (j) => [j.id, j.title, j.words, j.needs ?? null, j.href];
	add("jobs", { tasks, agent: "a1", person: "me", names: [["a1", "Builder"], ["a2", "Émile"]], asked: ["asked"], now: NOW, offset: 0 }, () => {
		const mine = people.agentJobs(tasks, "a1", "BU", NOW);
		return {
			on: mine.on.map(job),
			doneToday: mine.doneToday,
			started: people.startedJobs(tasks, "me", new Map([["a1", "Builder"], ["a2", "Émile"]]), () => "XX", NOW, new Set(["asked"])).map(job),
		};
	});
}
for (let n = 0; n < 6; n++) {
	const threads = some(draw(6), (i) => ({
		id: `th${i}`,
		need: pick([null, "review", "stuck", "input"]),
		computedTitle: `About ${i}`,
		lastActiveAt: iso(draw(3000) * 60_000),
	}));
	for (const you of [true, false])
		add("waiting", { threads, you, now: NOW }, () => {
			const jobs = people.waitingJobs(threads, NOW);
			return {
				jobs: jobs.map((j) => [j.id, j.title, j.words, j.needs, j.href]),
				stand: people.personStand(jobs, you),
			};
		});
}

// What an agent does now.
for (let n = 0; n < 30; n++) {
	const input = {
		paused: draw(8) === 0,
		unwritten: draw(8) === 0,
		running: some(pick([0, 0, 1, 2, 3]), (i) => ({ title: `Task ${i}`, startedAt: iso(draw(4000) * 60_000) })),
		asking: pick([0, 0, 1, 2]),
		nextRun: draw(2) ? { title: "Weekly", when: pick(["Every Monday", "in 3 hours", "Émile", "", "İn"]) } : null,
		now: NOW,
	};
	add("agentStand", input, (i) => people.agentStand(i));
}

// Why an agent starts, and when it next runs.
const realNow = Date.now;
Date.now = () => NOW;
const NEXT = [-DAY, -1, 0, 29_999, 30_000, 89_999, 90_000, 59 * 60_000, 59.5 * 60_000, HOUR, 1.5 * HOUR, 23.5 * HOUR, DAY - 30_001, DAY - 30_000, DAY, 1.5 * DAY, 9 * DAY];
for (const ms of NEXT) {
	const workflows = [{ id: "w", name: "Daily", paused: false, steps: [step("s1", { who: { type: "agent", agentId: "a1" }, schedule: "0 8 * * *", nextRunAt: iso(-ms) })] }];
	add("nextRun", { workflows, agent: "a1", now: NOW }, () => people.nextRunFromWorkflows(workflows, "a1"));
}
for (let n = 0; n < 20; n++) {
	const workflows = some(draw(4), (w) => ({
		id: `w${w}`,
		name: `Flow ${w}`,
		paused: draw(4) === 0,
		steps: some(1 + draw(2), (i) =>
			step(`s${i + 1}`, {
				who: { type: "agent", agentId: pick(["a1", "a1", "a2"]) },
				nextRunAt: draw(3) ? iso(-draw(5000) * 60_000) : null,
				...(draw(2) ? { schedule: "0 8 * * *" } : {}),
			}),
		),
	}));
	add("startRowsForAgent", { workflows, agent: "a1", name: "Ops", now: NOW }, () => ({
		rows: people.startRowsForAgent("Ops", "a1", workflows),
		next: people.nextRunFromWorkflows(workflows, "a1"),
	}));
}
Date.now = realNow;
for (let n = 0; n < 6; n++) {
	const follows = some(draw(5), (i) => ({
		id: `f${i}`,
		event: pick([...EVENTS, null]),
		objectId: draw(3) === 0 ? "o1" : null,
		paused: draw(2) === 0,
	}));
	add("startRows", { name: "Finn", follows }, () => people.startRows("Finn", follows));
}

// Small rules of an agent's page.
for (const owner of [null, "me", "other"])
	for (const teams of [[], [TEAMS[0]], [TEAMS[1]], TEAMS])
		add("viewerMayTake", { agent: { ownerUserId: owner, teams }, viewer: "me", teams: [TEAMS[0]] }, (i) =>
			people.viewerMayTake(i.agent, i.viewer, i.teams));
for (const hasRunner of [true, false])
	for (const held of [true, false])
		for (const movedAway of [true, false])
			add("runnerButtonState", { hasRunner, held, movedAway }, (i) => people.runnerButtonState(i));
for (const held of [true, false, null])
	add("applyMoveHere", { held, name: "Claude" }, (i) => {
		const r = people.applyMoveHereResult(i.held === null ? null : { held: i.held, movedAway: false }, i.name);
		return r.ok ? null : r.problem;
	});
for (const owner of [null, "Finn"])
	for (const home of [null, "Product"])
		add("assignment", { owner, home }, (i) => people.agentAssignmentLine(i.owner, i.home));
for (const id of ["p1", "gone", null, ""])
	add("defaultRunnerName", { id, users }, (i) => people.defaultRunnerName(i.id, i.users));
for (const version of ["1.0.0-rc.7+alpha", "unknown", "a b&c=d*e~f'é"])
	for (const platform of ["darwin", "linux x/y?#"])
		add("reportProblemUrl", { version, platform }, (i) => people.reportProblemUrl(i.version, i.platform));
for (const agent of [true, false])
	for (const paused of [true, false])
		for (const hasSessions of [true, false])
			for (const isMe of [true, false])
				add("agentStateLabel", { agent, paused, hasSessions, isMe }, agentStateLabel);
// The names the pages go by, as the person page makes them.
add("shortNames", { users }, (i) => i.users.map((u) => sidebar.shortName(u)));

const file = path.resolve(import.meta.dirname, "../../applications/native/src/page_words_cases.json");
fs.writeFileSync(file, `[\n${cases.map((c) => JSON.stringify(c)).join(",\n")}\n]\n`);
console.log(`${cases.length} cases, ${fs.statSync(file).size} bytes`);
