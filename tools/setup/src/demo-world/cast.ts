/**
 * The demo world's people and agents. Finn Olsen founded the company and is in
 * Product and Support; Maya Chen runs support. Builder and Growth work for
 * Finn in Product, Designer for Maya in Support, and Facilitation comes from
 * the Team habits plugin installed on the Olsen Labs global team. Finn holds the computer's key
 * (`demo-fixture.ts`), so he is who lands in the app.
 */

import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";
import { installPluginOutsideServer } from "@hyperidle/core-api";
import {
	documents,
	follows,
	type HyperIdleDb,
	orgEdges,
	pluginContributions,
	users,
	userTeams,
	workflowSteps,
	workflows,
} from "@hyperidle/db";
import { type HarnessType, PERSON_REASONS } from "@hyperidle/domain-model";
import { addSpaceFolder, ensureAgentSpace } from "@hyperidle/run-orchestration";
import {
	agentRunConfig,
	type RunnerDb,
	serviceConnections,
	serviceConnectionWithholds,
} from "@hyperidle/runner-db";
import { and, eq, inArray, isNotNull } from "drizzle-orm";
import {
	BUILDER_ID,
	DESIGNER_ID,
	FACILITATION_ID,
	FOUNDER_ID,
	GROWTH_ID,
	MAYA_ID,
	OLSEN_LABS_TEAM_ID,
	PRODUCT_TEAM_ID,
	RUN_CLAUDE_FOUNDER_ID,
	SUPPORT_TEAM_ID,
	TEAM_HABITS_DIR,
} from "./ids.js";
import type { DemoClock } from "./time.js";

interface PersonSpec {
	readonly id: string;
	readonly name: string;
	readonly role: "founder" | "member";
	readonly discipline: string;
	readonly teams: readonly string[];
	readonly sinceDays: number;
	/** What they do, in a few words. */
	readonly what: string;
	/** What agents should know when they work with them. */
	readonly about: string;
}

interface AgentSpec {
	readonly id: string;
	readonly name: string;
	readonly owner: string;
	readonly team: string;
	readonly discipline: string;
	readonly harness: HarnessType;
	readonly sinceDays: number;
	readonly what: string;
}

const PEOPLE: readonly PersonSpec[] = [
	{
		id: FOUNDER_ID,
		name: "Finn Olsen",
		role: "founder",
		discipline: "Product",
		teams: [OLSEN_LABS_TEAM_ID, PRODUCT_TEAM_ID, SUPPORT_TEAM_ID],
		sinceDays: 98,
		what: "Founder. Product and pricing.",
		about: `# About Finn

Founder. I decide what gets built and what customers see.

- Ask me before anything reaches customers: the words, the prices, the emails.
- Give me the date and the amount together, never the date alone.
- I answer questions within a few hours on weekdays.`,
	},
	{
		id: MAYA_ID,
		name: "Maya Chen",
		role: "member",
		discipline: "Support",
		teams: [OLSEN_LABS_TEAM_ID, PRODUCT_TEAM_ID, SUPPORT_TEAM_ID],
		sinceDays: 97,
		what: "Support and ops.",
		about: `# About Maya

I run support and everything that goes out to customers.

- I send replies to customers myself; draft them, never send them.
- Tickets tagged trial-end are about billing after a trial.`,
	},
];

const AGENTS: readonly AgentSpec[] = [
	{
		id: BUILDER_ID,
		name: "Builder",
		what: "Builds and ships.",
		owner: FOUNDER_ID,
		team: PRODUCT_TEAM_ID,
		discipline: "Engineering",
		harness: "claude-code",
		sinceDays: 98,
	},
	{
		id: GROWTH_ID,
		name: "Growth",
		what: "Trials and pricing: numbers and experiments.",
		owner: FOUNDER_ID,
		team: PRODUCT_TEAM_ID,
		discipline: "Growth",
		harness: "codex",
		sinceDays: 87,
	},
	{
		id: DESIGNER_ID,
		name: "Designer",
		what: "Pages and copy.",
		owner: MAYA_ID,
		team: SUPPORT_TEAM_ID,
		discipline: "Design",
		harness: "claude-code",
		sinceDays: 81,
	},
];

/** Folders symlinked into each agent's space. */
const FOLDERS = [
	{
		name: "northwind",
		readme: "# Northwind\n\nThe app: sign-up, trials, billing.\n",
		agent: BUILDER_ID,
	},
	{
		name: "northwind-site",
		readme: "# Northwind site\n\nThe marketing site and pricing page.\n",
		agent: DESIGNER_ID,
	},
] as const;

/** Where the demo keeps what lives on this computer, beside its database. */
export interface DemoWorldPlaces {
	/** Where the server keeps installed plugins, so the demo's plugin can put its own version back. */
	readonly pluginsBaseDir?: string;
	/**
	 * Where the agents' code repos are made. Without it the demo has no folders: a folder that is
	 * not on this computer only fails every session that mounts it.
	 */
	readonly foldersDir?: string;
	/**
	 * The spaces base directory. Required alongside `foldersDir` to symlink repos into each agent's
	 * space. Without it, folder seeding is skipped.
	 */
	readonly spacesDir?: string;
}

/**
 * A folder is a real git repo on this computer, or an agent's session cannot mount it: make one
 * with a README on `main` the first time.
 */
function makeRepo(dir: string, readme: string): void {
	if (fs.existsSync(path.join(dir, ".git"))) return;
	fs.mkdirSync(dir, { recursive: true });
	fs.writeFileSync(path.join(dir, "README.md"), readme);
	const git = (...args: string[]): void => {
		execFileSync("git", args, { cwd: dir, stdio: "ignore" });
	};
	git("init", "-q", "-b", "main");
	git("add", "README.md");
	git(
		"-c",
		"user.name=Finn Olsen",
		"-c",
		"user.email=finn@northwind.test",
		"commit",
		"-q",
		"-m",
		"Start",
	);
}

/**
 * Seed each demo agent's space folders by symlinking repos into the agent's space.
 * Creates a space directory for each agent under `spacesDir/<agentId>` and symlinks
 * the repo there using `addSpaceFolder` from run-orchestration.
 */
async function seedFolders(
	runnerDb: RunnerDb,
	foldersDir: string,
	spacesDir: string,
): Promise<void> {
	const agentNameById = new Map(AGENTS.map((a) => [a.id, a.name]));
	for (const folder of FOLDERS) {
		const repo = path.join(foldersDir, folder.name);
		makeRepo(repo, folder.readme);
		const agentName = agentNameById.get(folder.agent);
		if (!agentName) continue;
		const spacePath = await ensureAgentSpace(
			runnerDb,
			folder.agent,
			agentName,
			undefined,
			spacesDir,
		);
		const result = addSpaceFolder(spacePath, repo, folder.name);
		if (!result.ok && result.code !== "CONFLICT") {
			throw new Error(
				`seedFolders: could not add '${folder.name}' to ${folder.agent}: ${result.code}`,
			);
		}
	}
}

/**
 * The services each person connected, as MCP servers; every agent of theirs reaches them unless
 * kept from one. Builder does not get the payment or drive ones.
 */
const SERVICES = [
	{
		id: "demo-sc-zendesk",
		user: FOUNDER_ID,
		service: "Zendesk",
		url: "https://mcp.zendesk.com/mcp",
		keptFrom: [],
	},
	{
		id: "demo-sc-stripe",
		user: FOUNDER_ID,
		service: "Stripe",
		url: "https://mcp.stripe.com",
		keptFrom: [BUILDER_ID],
	},
	{
		id: "demo-sc-drive",
		user: FOUNDER_ID,
		service: "Google Drive",
		url: "https://drivemcp.googleapis.com/mcp",
		keptFrom: [BUILDER_ID],
	},
	{
		id: "demo-sc-figma",
		user: MAYA_ID,
		service: "Figma",
		url: "https://mcp.figma.com/mcp",
		keptFrom: [],
	},
] as const;

/** What a person edited after the plugin installed it, so a reinstall leaves it alone. */
const PLUGIN_EDITS = [
	{
		title: "Facilitation — identity",
		by: MAYA_ID,
		daysAgo: 14,
		add: "- Keep a proposal short enough to read in two minutes.",
	},
	{
		title: "Propose a change to How we work",
		by: FOUNDER_ID,
		daysAgo: 6,
		add: "Ask Maya before you propose a change to how reviews work.",
	},
] as const;

export async function seedCast(
	db: HyperIdleDb,
	runnerDb: RunnerDb,
	clock: DemoClock,
	opts: DemoWorldPlaces,
): Promise<void> {
	// Default runner for each team = earliest-joined person (highest sinceDays = furthest in the past).
	const teamDefaultRunner = new Map<string, string>(); // teamId → personId
	for (const person of PEOPLE) {
		for (const teamId of person.teams) {
			const existingId = teamDefaultRunner.get(teamId);
			const existingPerson = existingId ? PEOPLE.find((p) => p.id === existingId) : undefined;
			const existingSince = existingPerson?.sinceDays ?? 0;
			if (
				person.sinceDays > existingSince ||
				(person.sinceDays === existingSince && person.id < (existingId ?? ""))
			) {
				teamDefaultRunner.set(teamId, person.id);
			}
		}
	}

	for (const person of PEOPLE) {
		await db
			.insert(users)
			.values({
				id: person.id,
				kind: "human",
				name: person.name,
				role: person.role,
				discipline: person.discipline,
				what: person.what,
				status: "active",
				createdAt: clock.daysAgo(person.sinceDays),
			})
			.onConflictDoNothing();
		for (const teamId of person.teams) {
			const isDefaultRunner = teamDefaultRunner.get(teamId) === person.id;
			await db
				.insert(userTeams)
				.values({ userId: person.id, teamId, isDefaultRunner })
				.onConflictDoNothing();
			// The setup flow's team creation records the same edge for a real team.
			await db
				.insert(orgEdges)
				.values({
					id: `demo-org-edge-${person.id}-${teamId}`,
					fromUserId: person.id,
					mechanism: "team",
					target: teamId,
					createdAt: clock.daysAgo(person.sinceDays),
				})
				.onConflictDoNothing();
		}
		// What a person is told about: every reason, as every new person starts.
		for (const event of PERSON_REASONS) {
			await db
				.insert(follows)
				.values({
					id: `demo-follow-${person.id}-${event.replace(".", "-")}`,
					userId: person.id,
					event,
					objectId: null,
					paused: false,
					createdAt: clock.daysAgo(person.sinceDays),
					updatedAt: clock.daysAgo(person.sinceDays),
				})
				.onConflictDoNothing();
		}
	}

	for (const person of PEOPLE) {
		await db
			.insert(documents)
			.values({
				id: `demo-doc-about-${person.id}`,
				scopeKind: "user",
				scopeId: person.id,
				title: `About ${person.name}`,
				body: person.about,
				format: "markdown",
				status: "active",
				slot: "agent_file",
				parentKind: "agent",
				parentId: person.id,
				updatedBy: person.id,
				createdAt: clock.daysAgo(person.sinceDays),
				updatedAt: clock.daysAgo(30),
			})
			.onConflictDoNothing();
	}

	for (const service of SERVICES) {
		await runnerDb
			.insert(serviceConnections)
			.values({
				id: service.id,
				userId: service.user,
				service: service.service,
				authSource: "mcp",
				serverUrl: service.url,
				health: "working",
				createdAt: clock.daysAgo(60),
				updatedAt: clock.daysAgo(60),
			})
			.onConflictDoNothing();
	}

	for (const agent of AGENTS) {
		await db
			.insert(users)
			.values({
				id: agent.id,
				kind: "ai",
				name: agent.name,
				role: "agent",
				agentCategory: "individual",
				ownerUserId: agent.owner,
				discipline: agent.discipline,
				what: agent.what,
				status: "active",
				createdAt: clock.daysAgo(agent.sinceDays),
			})
			.onConflictDoNothing();
		await db
			.insert(userTeams)
			.values({ userId: agent.id, teamId: agent.team })
			.onConflictDoNothing();
		await setRunConfig(runnerDb, agent.id, agent.harness);
	}

	await db
		.insert(users)
		.values({
			id: RUN_CLAUDE_FOUNDER_ID,
			kind: "ai",
			name: "Claude for Finn",
			role: "agent",
			agentCategory: "individual",
			ownerUserId: FOUNDER_ID,
			program: "claude",
			run: true,
			status: "retired",
			createdAt: clock.at(0, "14:30"),
		})
		.onConflictDoNothing();
	await db
		.insert(userTeams)
		.values({ userId: RUN_CLAUDE_FOUNDER_ID, teamId: PRODUCT_TEAM_ID })
		.onConflictDoNothing();

	if (opts.foldersDir && opts.spacesDir)
		await seedFolders(runnerDb, opts.foldersDir, opts.spacesDir);

	for (const service of SERVICES)
		for (const agentUserId of service.keptFrom)
			await runnerDb
				.insert(serviceConnectionWithholds)
				.values({ connectionId: service.id, agentUserId, createdAt: clock.daysAgo(60) })
				.onConflictDoNothing();

	await seedGrowthsMonday(db, clock);
	await seedTeamHabits(db, runnerDb, clock, opts.pluginsBaseDir);
}

async function setRunConfig(
	runnerDb: RunnerDb,
	agentId: string,
	harnessType: HarnessType,
): Promise<void> {
	await runnerDb
		.insert(agentRunConfig)
		.values({ agentUserId: agentId, harnessType })
		.onConflictDoUpdate({
			target: agentRunConfig.agentUserId,
			set: { harnessType },
		});
}

/** Growth's reason to start: every Monday at 07:00 it reads last week's support tickets. */
async function seedGrowthsMonday(db: HyperIdleDb, clock: DemoClock): Promise<void> {
	const id = "demo-wf-growth-weekly-themes";
	await db
		.insert(workflows)
		.values({
			id,
			teamId: PRODUCT_TEAM_ID,
			name: "Support themes, weekly",
			paused: false,
			createdAt: clock.daysAgo(84),
			updatedAt: clock.daysAgo(84),
		})
		.onConflictDoNothing();
	await db
		.insert(workflowSteps)
		.values({
			id,
			workflowId: id,
			position: 0,
			who: JSON.stringify({ type: "agent", agentId: GROWTH_ID }),
			schedule: "0 7 * * 1",
			nextRunAt: clock.at(clock.daysSinceMonday - 7, "07:00"),
			createdAt: clock.daysAgo(84),
			updatedAt: clock.daysAgo(84),
		})
		.onConflictDoNothing();
	await db
		.insert(documents)
		.values({
			id: `demo-doc-prompt-${id}`,
			scopeKind: "team",
			scopeId: PRODUCT_TEAM_ID,
			title: "Support themes, weekly",
			body: "Read last week's support tickets and say what people struggled with most: the number of tickets, the top theme, and anything new.",
			format: "markdown",
			status: "active",
			slot: "prompt",
			parentKind: "workflow",
			parentId: id,
			updatedBy: FOUNDER_ID,
			createdAt: clock.daysAgo(84),
			updatedAt: clock.daysAgo(84),
		})
		.onConflictDoNothing();
}

/**
 * Team habits, installed for the Olsen Labs global team through the real install
 * path the day the company started; Facilitation runs on Claude Code. Two of its
 * documents were edited by a person since, which detaches them from the plugin.
 */
async function seedTeamHabits(
	db: HyperIdleDb,
	runnerDb: RunnerDb,
	clock: DemoClock,
	pluginsBaseDir: string | undefined,
): Promise<void> {
	const view = await installPluginOutsideServer(db, {
		source: {
			kind: "folder",
			path: TEAM_HABITS_DIR,
			scope: { kind: "team", teamId: OLSEN_LABS_TEAM_ID },
		},
		actor: FOUNDER_ID,
		now: clock.daysAgo(98),
		...(pluginsBaseDir ? { pluginsBaseDir } : {}),
	});
	await setRunConfig(runnerDb, FACILITATION_ID, "claude-code");
	// The install counts the next Friday from its own date, long past; the
	// Fridays since then have run, so the next one is still to come.
	const daysToFriday = (4 - clock.daysSinceMonday + 7) % 7 || 7;
	const olsenWorkflows = db
		.select({ id: workflows.id })
		.from(workflows)
		.where(eq(workflows.teamId, OLSEN_LABS_TEAM_ID));
	await db
		.update(workflowSteps)
		.set({ nextRunAt: clock.at(-daysToFriday, "16:00") })
		.where(
			and(inArray(workflowSteps.workflowId, olsenWorkflows), isNotNull(workflowSteps.schedule)),
		);

	for (const edit of PLUGIN_EDITS) {
		const contribution = view.contributions.find(
			(c) => c.kind === "document" && c.label === edit.title,
		);
		if (!contribution) throw new Error(`Team habits did not contribute "${edit.title}"`);
		const [doc] = await db
			.select({ body: documents.body })
			.from(documents)
			.where(eq(documents.id, contribution.entityId));
		await db
			.update(documents)
			.set({
				body: `${doc?.body.trimEnd() ?? ""}\n${edit.add}\n`,
				updatedBy: edit.by,
				updatedAt: clock.daysAgo(edit.daysAgo),
				version: 2,
			})
			.where(eq(documents.id, contribution.entityId));
		await db
			.update(pluginContributions)
			.set({ detachedAt: clock.daysAgo(edit.daysAgo), detachedBy: edit.by })
			.where(
				and(
					eq(pluginContributions.pluginId, view.id),
					eq(pluginContributions.entityId, contribution.entityId),
				),
			);
	}
}
