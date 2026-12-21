/**
 * `search_users` / `open_user` / `edit_user` — the user module's own action
 * list, declared the way `@hyperidle/task`/`@hyperidle/thread`/
 * `@hyperidle/document`/`@hyperidle/settings` each declare theirs.
 * Declared in `framework/domain-model/src/actions/user.ts`.
 *
 * `Action`/`ActionContext` are this Service's own structural mirror
 * (`./action-types.js`). Everything this module reaches outside its own
 * tables (`users`, `teams`, `org_edges`, `follows`, `inbox`)
 * arrives through `UserActionsDeps`, bound in `compose.ts` — documents
 * through the composed `search_documents`/`edit_document` runners.
 */
import type { Change, HyperIdleDb, NewChange, NewUser, Team, WriteExecutor } from "@hyperidle/db";
import {
	type AddFollowInput,
	type AgentCategory,
	type EditUserInput,
	editUser as editUserDeclaration,
	editUserInvariants,
	type FollowEventName,
	type InboxReason,
	type OpenUserInput,
	type OrgEdgeMechanism,
	openUser as openUserDeclaration,
	PERSON_REASONS,
	type Problem,
	type SearchUsersInput,
	SYSTEM_ACTOR_ID,
	searchUsers as searchUsersDeclaration,
	teamMembershipProblems,
	type UserKind,
	type UserRow,
	type UserStatus,
	type UserView,
} from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import { objectEvent } from "@hyperidle/event-bus";
import type {
	Action,
	ActionContext,
	EditDocumentRunFn,
	SearchDocumentsRunFn,
} from "./action-types.js";
import { type AgentIdentityPort, createAgentIdentityPort } from "./agent-identity.js";
import {
	deleteFollow,
	insertFollow,
	listFollows,
	listInboxRows,
	markInboxRead,
	markInboxSeen,
	updateFollow,
} from "./follows-store.js";
import { deleteOrgEdge, listOrgEdges, resolveDisciplineUsers, upsertOrgEdge } from "./org-edges.js";
import {
	clearUnownedTeamAgentKeys,
	createTeam,
	ensureDefaultRunner,
	getGlobalTeam,
	getTeam,
	listDefaultRunners,
	listTeams,
	repairDefaultRunner,
	setDefaultRunner,
} from "./team-lookup.js";
import { giveUserKey, newUserKey } from "./user-key.js";
import {
	findUser,
	insertUser,
	listUsers,
	setUserTeams,
	type UserWithTeams,
	updateUser,
} from "./user-store.js";

// ---------------------------------------------------------------------------
// The deps bag — everything this module reaches outside its own tables.
// ---------------------------------------------------------------------------

export interface UserActionsDeps {
	readonly changes: {
		readonly appendChange: (exec: WriteExecutor, row: NewChange) => Promise<Change>;
		readonly listByIds: (
			db: HyperIdleDb,
			ids: readonly string[],
			actor: string,
		) => Promise<readonly Change[]>;
	};
	readonly searchDocuments: SearchDocumentsRunFn;
	readonly editDocument: EditDocumentRunFn;
	/**
	 * A person changed what a plugin may have added — an agent's name, discipline or what it
	 * does — so the plugin's version is no longer the one in use. Called inside the edit's
	 * transaction; a row no plugin added is left alone by the binding.
	 */
	readonly onPluginPartEdited: (
		exec: WriteExecutor,
		kind: "agent" | "workflow",
		entityId: string,
		actor: string,
		at: string,
	) => Promise<void>;
	/** Counts live connections for the agent and runner presence for the run owner. */
	readonly getRunnerConnectionCount?: (agentId: string, ownerId?: string | null) => number;
}

type Result<T> = { ok: true; data: T } | { ok: false; problems: Problem[] };

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

function problem(code: string, message: string, path?: string): { ok: false; problems: Problem[] } {
	return { ok: false, problems: [{ code, message, ...(path ? { path } : {}) }] };
}

/** `internal: true`, actor stamped to the agent whose scoped document this
 * touches — the read-only, system-level lookups `open_user`/`edit_user` make
 * for an agent's identity/skill documents. `resolveViewer` (`@hyperidle/document`)
 * grants a `scopeKind: "user"` document to its own scope id regardless of who
 * is actually asking, so these lookups run as the agent, the same way
 * `agent-identity.ts`'s `identityIdsFor` accepts an explicit `viewerActor`
 * rather than trusting whoever is asking. */
function internalCtx(ctx: ActionContext, subjectId: string): ActionContext {
	return { ...ctx, actor: subjectId, internal: true };
}

/** The teams named — each found by name (oldest), or created. */
async function findOrCreateTeams(
	tx: HyperIdleDb,
	names: readonly string[],
	now: string,
): Promise<Array<{ id: string; name: string }>> {
	const teams: Array<{ id: string; name: string }> = [];
	for (const name of new Set(names)) {
		const found = await getTeam(tx, { name });
		if (found) {
			teams.push({ id: found.id, name });
			continue;
		}
		const teamId = `team-${crypto.randomUUID()}`;
		await createTeam(tx, { id: teamId, name, createdAt: now });
		teams.push({ id: teamId, name });
	}
	return teams;
}

async function teamNames(db: HyperIdleDb, ids: readonly string[]): Promise<string[]> {
	return (await listTeams(db, { ids })).map((t) => t.name);
}

/** `teamMembershipProblems` for a user about to be in `teams` (names) — read what the
 * input alone cannot say: the owner's teams. */
async function membershipProblemsFor(
	db: HyperIdleDb,
	subject: {
		readonly kind: string;
		readonly ownerUserId: string | null;
	},
	teams: readonly string[],
): Promise<Problem[]> {
	const owner = subject.ownerUserId ? await findUser(db, { id: subject.ownerUserId }) : undefined;
	return teamMembershipProblems({
		kind: subject.kind,
		teams,
		ownerTeams: owner ? await teamNames(db, owner.teamIds) : null,
	});
}

/** Batch-builds `UserRow`s — the teams and outgoing org edges of every row,
 * in a fixed number of queries regardless of how many rows. */
async function toUserRows(
	db: HyperIdleDb,
	rows: readonly UserWithTeams[],
	getRunnerConnectionCount?: (agentId: string, ownerId?: string | null) => number,
): Promise<UserRow[]> {
	if (rows.length === 0) return [];
	const allTeamIds = [...new Set(rows.flatMap((r) => r.teamIds))];
	const teamRows: Team[] = await listTeams(db, { ids: allTeamIds });
	const teamById = new Map(teamRows.map((t) => [t.id, t] as const));
	const defaultRunnerById = await listDefaultRunners(db, allTeamIds);

	const edgeRows = await listOrgEdges(db, { fromUserIds: rows.map((r) => r.id) });
	const disciplineTargets = [
		...new Set(edgeRows.filter((e) => e.mechanism === "discipline").map((e) => e.target)),
	];
	const resolvedByTarget = await resolveDisciplineUsers(db, disciplineTargets);
	const edgesByUser = new Map<
		string,
		Array<{
			id: string;
			mechanism: OrgEdgeMechanism;
			target: string;
			resolvedUserIds: string[];
		}>
	>();
	for (const e of edgeRows) {
		const mechanism = e.mechanism as OrgEdgeMechanism;
		const list = edgesByUser.get(e.fromUserId) ?? [];
		list.push({
			id: e.id,
			mechanism,
			target: e.target,
			resolvedUserIds:
				mechanism === "discipline" ? [...(resolvedByTarget.get(e.target) ?? [])] : [],
		});
		edgesByUser.set(e.fromUserId, list);
	}

	return rows.map((r) => {
		const teams = r.teamIds.flatMap((id) => {
			const team = teamById.get(id);
			if (!team) return [];
			return [
				{
					id: team.id,
					name: team.name,
					isGlobal: team.isGlobal,
					defaultRunnerId: defaultRunnerById.get(team.id) ?? null,
				},
			];
		});
		return {
			id: r.id,
			kind: r.kind as UserKind,
			name: r.name,
			role: r.role,
			status: r.status as UserStatus,
			avatarUrl: r.avatarUrl ?? null,
			createdAt: r.createdAt,
			agentCategory: (r.agentCategory as AgentCategory | null) ?? null,
			ownerUserId: r.ownerUserId ?? null,
			health: r.health ?? null,
			discipline: r.discipline ?? null,
			what: r.what ?? null,
			run: r.run ?? false,
			program: r.program ?? null,
			hasKey: r.keyHash !== null && r.keyHash !== undefined,
			runnerConnected: getRunnerConnectionCount
				? getRunnerConnectionCount(r.id, r.run ? r.ownerUserId : null) > 0
				: undefined,
			teams,
			edges: edgesByUser.get(r.id) ?? [],
		};
	});
}

function stringifyChange(row: {
	before: Record<string, unknown> | null;
	after: Record<string, unknown>;
}): { before: string | null; after: string } {
	return {
		before: row.before === null ? null : JSON.stringify(row.before),
		after: JSON.stringify(row.after),
	};
}

// ---------------------------------------------------------------------------
// search_users
// ---------------------------------------------------------------------------

function makeSearchUsersRun(deps: UserActionsDeps) {
	return async function searchUsersRun(
		ctx: ActionContext,
		input: SearchUsersInput,
	): Promise<Result<UserRow[]>> {
		const rows = await listUsers(ctx.db, {
			ids: input.ids,
			kind: input.kind,
			ownerUserId: input.ownerUserId,
			status: input.status,
			nameContains: input.name,
			discipline: input.discipline,
			...(input.teamId !== undefined ? { teamIds: [input.teamId] } : {}),
		});
		const requestedIds = input.ids ?? [];
		const listed = rows.filter(
			(r) =>
				(r.role !== "system" || requestedIds.includes(r.id)) &&
				// Run rows are hidden unless explicitly requested by id or runs:true.
				(!r.run || input.runs === true || requestedIds.includes(r.id)),
		);
		const views = await toUserRows(ctx.db, listed, deps.getRunnerConnectionCount);
		views.sort((a, b) => a.name.localeCompare(b.name));
		const limit = input.limit ?? (input.runs ? views.length : 500);
		return { ok: true, data: views.slice(0, limit) };
	};
}

// ---------------------------------------------------------------------------
// open_user
// ---------------------------------------------------------------------------

async function buildUserView(
	ctx: ActionContext,
	deps: UserActionsDeps,
	userRow: UserWithTeams | null,
	isSelf: boolean,
	unread = false,
): Promise<UserView> {
	if (!userRow) {
		return {
			user: null,
			documentIds: [],
			follows: [],
			inbox: null,
		};
	}

	const [row] = await toUserRows(ctx.db, [userRow]);
	if (!row) throw new Error("open_user: toUserRows dropped a row it was given");

	let documentIds: UserView["documentIds"] = [];
	const ownDocs = await deps.searchDocuments(internalCtx(ctx, userRow.id), {
		parent: { kind: "agent", id: userRow.id },
	});
	if (ownDocs.ok) {
		const slots = userRow.kind === "ai" ? ["agent_file", "skill", "rule"] : ["agent_file"];
		documentIds = ownDocs.data
			.filter((d) => slots.includes(d.slot) && d.status !== "archived")
			.map((d) => ({ slot: d.slot, id: d.id }));
	}

	const followRows = await listFollows(ctx.db, { userId: userRow.id });
	const follows = followRows.map((f) => ({
		id: f.id,
		event: f.event as FollowEventName,
		objectId: f.objectId,
		paused: f.paused,
	}));

	let inbox: UserView["inbox"] = null;
	if (isSelf) {
		const visible: NonNullable<UserView["inbox"]>[number][] = [];
		for (let offset = 0; visible.length < 50; offset += 50) {
			const inboxRows = await listInboxRows(ctx.db, {
				userId: userRow.id,
				limit: 50,
				unread,
				offset,
			});
			if (!inboxRows.length) break;
			const changeRows = await deps.changes.listByIds(
				ctx.db,
				inboxRows.flatMap((r) => (r.changeId ? [r.changeId] : [])),
				ctx.actor,
			);
			const changeById = new Map(changeRows.map((c) => [c.id, objectEvent(c).change] as const));
			visible.push(
				...inboxRows
					.filter((r) => !r.changeId || changeById.has(r.changeId))
					.map((r) => ({
						id: r.id,
						reason: r.reason as InboxReason,
						change: r.changeId ? (changeById.get(r.changeId) ?? null) : null,
						followId: r.followId,
						objectId: r.objectId,
						createdAt: r.createdAt,
						seenAt: r.seenAt,
						readAt: r.readAt,
					})),
			);
			if (inboxRows.length < 50) break;
		}
		inbox = visible.slice(0, 50);
	}

	return {
		user: row,
		documentIds,
		follows,
		inbox,
	};
}

function makeOpenUserRun(deps: UserActionsDeps) {
	return async function openUserRun(
		ctx: ActionContext,
		input: OpenUserInput,
	): Promise<Result<UserView>> {
		const targetId = input.id ?? ctx.actor;
		const userRow = await findUser(ctx.db, { id: targetId });
		if (!userRow) {
			if (input.id !== undefined)
				return problem("not_found", `No user with id '${input.id}'.`, "id");
			// First-run: the caller has no row of its own yet.
			const data = await buildUserView(ctx, deps, null, true);
			return { ok: true, data };
		}
		const isSelf = userRow.id === ctx.actor;
		const data = await buildUserView(ctx, deps, userRow, isSelf, input.unread === true);
		return { ok: true, data };
	};
}

// ---------------------------------------------------------------------------
// edit_user — no per-follow validation needed (follows are event+objectId+paused only)
// ---------------------------------------------------------------------------

/** An agent's `agent_file` says who it is; a person's says what agents should know about them. */
function identityTitle(kind: string, name: string): string {
	return kind === "ai" ? `${name} — identity` : `About ${name}`;
}

// ---------------------------------------------------------------------------
// edit_user — create
// ---------------------------------------------------------------------------

async function createUserRun(
	ctx: ActionContext,
	deps: UserActionsDeps,
	identity: AgentIdentityPort,
	input: EditUserInput,
): Promise<Result<UserView>> {
	const now = ctx.now;
	const kind = input.kind as UserKind;
	const name = input.name as string;

	// Nobody yet (a joiner, a laptop's first start) may only make themselves; the first person is the founder.
	const callerRow = await findUser(ctx.db, { id: ctx.actor });
	if (!callerRow && kind !== "human") {
		return problem("unknown_actor", "Only a person may make an agent.", "kind");
	}
	const firstPerson = !callerRow && (await findUser(ctx.db, { kind: "human" })) === undefined;
	if (kind !== "human" && (input.follows?.add?.length ?? 0) > 0) {
		return problem("person_only", "Follows belong to people, not agents.", "follows");
	}

	if (input.ownerUserId !== undefined) {
		const ownerRow = await findUser(ctx.db, { id: input.ownerUserId });
		if (!ownerRow)
			return problem("unknown_owner", `No user with id '${input.ownerUserId}'.`, "ownerUserId");
	}
	const teamNamesIn = input.teams ?? [];
	const membership = await membershipProblemsFor(
		ctx.db,
		{ kind, ownerUserId: input.ownerUserId ?? null },
		teamNamesIn,
	);
	if (membership.length > 0) return { ok: false, problems: membership };

	// Only a "direct" edge's target is a userId — "team"'s is a teamId, and
	// "discipline"'s is an open-vocabulary craft string nothing enumerates
	// (same rule as `documents.discipline`). Checking every edge against
	// `users` regardless of mechanism would refuse every non-direct edge.
	for (const e of input.edges?.add ?? []) {
		if (e.mechanism !== "direct") continue;
		const target = await findUser(ctx.db, { id: e.target });
		if (!target) return problem("unknown_user", `No user with id '${e.target}'.`, "edges");
	}

	const status: UserStatus = input.status ?? "active";

	const id = crypto.randomUUID();
	const changeActor = callerRow ? ctx.actor : id;
	const agentCategory: AgentCategory | null =
		kind === "ai" ? (input.agentCategory ?? (input.ownerUserId ? "individual" : "team")) : null;
	const role = input.role ?? (kind === "human" ? (firstPerson ? "founder" : "member") : "agent");

	const values: NewUser = {
		id,
		kind,
		name,
		role,
		status,
		avatarUrl: input.avatarUrl ?? null,
		createdAt: now,
		agentCategory,
		ownerUserId: input.ownerUserId ?? null,
		health: input.health ?? null,
		// Explicit only — never inherited from anything.
		discipline: input.discipline ?? null,
		what: input.what ?? null,
		run: input.run === true,
	};

	let mainChangeRow: Change | undefined;
	let teams: Array<{ id: string; name: string }> = [];

	await ctx.db.transaction(async (txRaw) => {
		const tx = txRaw as HyperIdleDb;
		teams = await findOrCreateTeams(tx, teamNamesIn, now);

		// Every new person auto-joins the global team.
		if (kind === "human") {
			const globalTeam = await getGlobalTeam(tx);
			if (globalTeam && !teams.some((t) => t.id === globalTeam.id)) {
				teams = [...teams, { id: globalTeam.id, name: globalTeam.name }];
			}
		}

		await insertUser(tx, values);
		await setUserTeams(
			tx,
			id,
			teams.map((t) => t.id),
		);

		// Ensure each team has a default runner; set this person if none exists.
		if (kind === "human") {
			for (const team of teams) {
				await ensureDefaultRunner(tx, team.id, id);
			}
		}

		for (const e of input.edges?.add ?? []) {
			await upsertOrgEdge(tx, { fromUserId: id, mechanism: e.mechanism, target: e.target });
		}

		// A new person is told about every reason until they switch one off.
		const given = input.follows?.add ?? [];
		const reasons: AddFollowInput[] =
			kind === "human"
				? PERSON_REASONS.filter((r) => !given.some((g) => g.event === r)).map((event) => ({
						event,
					}))
				: [];
		for (const f of [...reasons, ...given]) {
			await insertFollow(tx, {
				id: crypto.randomUUID(),
				userId: id,
				event: f.event ?? "",
				objectId: f.objectId ?? null,
				paused: f.paused ?? false,
				createdAt: now,
				updatedAt: now,
			});
		}

		const { before, after } = stringifyChange({
			before: null,
			after: {
				kind,
				name,
				role,
				status,
				teamIds: teams.map((t) => t.id),
				ownerUserId: values.ownerUserId,
			},
		});
		mainChangeRow = await deps.changes.appendChange(tx, {
			id: crypto.randomUUID(),
			object: "user",
			objectId: id,
			kind: "created",
			actor: changeActor,
			before,
			after,
			at: now,
		});
	});

	if (input.identity !== undefined) {
		await identity.upsertAgentIdentity(ctx.db, {
			agentId: id,
			title: identityTitle(kind, name),
			body: input.identity ?? "",
			updatedBy: ctx.actor,
		});
	}
	if (mainChangeRow) ctx.eventBus.emit(objectEvent(mainChangeRow));

	const userRow = await findUser(ctx.db, { id });
	const data = await buildUserView(ctx, deps, userRow ?? null, true);
	return { ok: true, data };
}

// ---------------------------------------------------------------------------
// edit_user — edit an existing user
// ---------------------------------------------------------------------------

const IDENTITY_FIELDS = [
	"name",
	"role",
	"avatarUrl",
	"status",
	"health",
	"discipline",
	"what",
] as const;

/** The agent fields a plugin's manifest declares, so the ones a plugin's version can be put back over. */
const PLUGIN_AGENT_FIELDS = ["name", "discipline", "what"] as const;

function touchesIdentityFields(input: EditUserInput): boolean {
	return IDENTITY_FIELDS.some((f) => input[f] !== undefined);
}

async function editExistingUserRun(
	ctx: ActionContext,
	deps: UserActionsDeps,
	identity: AgentIdentityPort,
	input: EditUserInput,
): Promise<Result<UserView>> {
	const id = input.id as string;
	const now = ctx.now;
	const existing = await findUser(ctx.db, { id });
	if (!existing) return problem("not_found", `No user with id '${id}'.`, "id");

	// Follows belong only to people — agents cannot have them
	const willTouchFollows =
		(input.follows?.add?.length ?? 0) > 0 ||
		(input.follows?.change?.length ?? 0) > 0 ||
		(input.follows?.remove?.length ?? 0) > 0;
	if (willTouchFollows && existing.kind !== "human") {
		return problem("person_only", "Follows belong to people, not agents.", "follows");
	}

	if (
		existing.kind === "human" &&
		(input.name !== undefined || input.avatarUrl !== undefined) &&
		ctx.actor !== id
	) {
		return problem(
			"own_profile_only",
			"Only this person may change their own name or avatar.",
			"name",
		);
	}
	if (input.status === "retired" && (existing.kind === "human" || existing.role === "system")) {
		return problem("cannot_retire", "A person or a system agent cannot be retired.", "status");
	}
	if (input.teams !== undefined) {
		const membership = await membershipProblemsFor(ctx.db, existing, input.teams);
		if (membership.length > 0) return { ok: false, problems: membership };
	}
	if (input.inbox !== undefined && ctx.actor !== id) {
		return problem("yourself_only", "Your inbox is edited on your own view only.", "inbox");
	}
	if (input.key !== undefined) {
		if (existing.kind !== "ai" || existing.role === "system") {
			return problem(
				"agents_only",
				"Only an agent is given a key here; a person gets theirs by signing in.",
				"key",
			);
		}
		if (existing.ownerUserId !== ctx.actor) {
			// Assigned to someone else — only that person may give a key.
			if (existing.ownerUserId !== null) {
				return problem(
					"not_assigned_to_you",
					"Only the person this agent works for, or someone in its team, may give it a key.",
					"key",
				);
			}
			// Unowned — allowed only when the actor is in one of the agent's teams.
			if (existing.teamIds.length === 0) {
				return problem(
					"not_assigned_to_you",
					"Only the person this agent works for, or someone in its team, may give it a key.",
					"key",
				);
			}
			const actorRow = await findUser(ctx.db, { id: ctx.actor });
			const actorTeamIds = new Set(actorRow?.teamIds ?? []);
			if (!existing.teamIds.some((t) => actorTeamIds.has(t))) {
				return problem(
					"not_assigned_to_you",
					"Only the person this agent works for, or someone in its team, may give it a key.",
					"key",
				);
			}
		}
	}

	// Only a "direct" edge's target is a userId — see the create-side `@lore`.
	for (const e of input.edges?.add ?? []) {
		if (e.mechanism !== "direct") continue;
		const target = await findUser(ctx.db, { id: e.target });
		if (!target) return problem("unknown_user", `No user with id '${e.target}'.`, "edges");
	}
	if (input.edges?.remove && input.edges.remove.length > 0) {
		const owned = await listOrgEdges(ctx.db, { fromUserIds: [id] });
		const ownedIds = new Set(owned.map((e) => e.id));
		for (const edgeId of input.edges.remove) {
			if (!ownedIds.has(edgeId))
				return problem("unknown_edge", `No edge '${edgeId}' on this user.`, "edges");
		}
	}

	const existingFollows = await listFollows(ctx.db, { userId: id });
	const existingFollowsById = new Map(existingFollows.map((f) => [f.id, f] as const));
	for (const change of input.follows?.change ?? []) {
		if (!existingFollowsById.has(change.id))
			return problem("unknown_follow", `No follow '${change.id}' on this user.`, "follows");
	}
	for (const removeId of input.follows?.remove ?? []) {
		if (!existingFollowsById.has(removeId))
			return problem("unknown_follow", `No follow '${removeId}' on this user.`, "follows");
	}

	// defaultRunnerFor: validate before the transaction
	if (input.defaultRunnerFor !== undefined) {
		const teamId = input.defaultRunnerFor;
		// Actor must be in the team (check ACTOR's memberships, not the target's)
		const actorRow = await findUser(ctx.db, { id: ctx.actor });
		if (!actorRow?.teamIds.includes(teamId)) {
			return problem(
				"not_in_team",
				"Only a member of the team may change its default runner.",
				"defaultRunnerFor",
			);
		}
		// Target (the person being edited) must be a human in the team
		if (existing.kind !== "human") {
			return problem("person_only", "The default runner must be a person.", "defaultRunnerFor");
		}
		// Membership check: use post-edit teams when input.teams is also provided, because
		// the person may be leaving the team in the same call (e.g. teams:["Solo"], defaultRunnerFor: acme).
		if (input.teams !== undefined) {
			// Resolve what team IDs the person will have after this edit.
			// Global team is silently re-added, so it always qualifies.
			const globalTeam = await getGlobalTeam(ctx.db);
			if (teamId !== globalTeam?.id) {
				const team = await getTeam(ctx.db, { id: teamId });
				if (!(team && input.teams.includes(team.name))) {
					return problem(
						"not_in_team",
						"The new default runner must be a member of that team after this edit.",
						"defaultRunnerFor",
					);
				}
			}
		} else if (!existing.teamIds.includes(teamId)) {
			return problem(
				"not_in_team",
				"The new default runner must be a member of that team.",
				"defaultRunnerFor",
			);
		}
	}

	const touchesTeams = input.teams !== undefined;
	const touchesDefaultRunner = input.defaultRunnerFor !== undefined;
	const touchesEdges =
		(input.edges?.add?.length ?? 0) > 0 || (input.edges?.remove?.length ?? 0) > 0;
	const touchesFollows =
		(input.follows?.add?.length ?? 0) > 0 ||
		(input.follows?.change?.length ?? 0) > 0 ||
		(input.follows?.remove?.length ?? 0) > 0;
	// @lore: key rotation must emit user.changed — the old runner's WS subscriber gets a nudge, drains, hits 401, and marks away; no 30 s sweep needed.
	const touchesKey = input.key !== undefined;
	const appendsChange =
		touchesIdentityFields(input) ||
		touchesTeams ||
		touchesDefaultRunner ||
		touchesEdges ||
		touchesFollows ||
		touchesKey;

	const before: Record<string, unknown> = {};
	const after: Record<string, unknown> = {};
	for (const f of IDENTITY_FIELDS) {
		if (input[f] !== undefined) {
			before[f] = existing[f] ?? null;
			after[f] = input[f];
		}
	}
	if (touchesKey) after.keyRotated = true;
	if (touchesEdges) after.edges = true;
	if (touchesFollows) after.follows = true;
	if (touchesDefaultRunner) after.defaultRunner = { teamId: input.defaultRunnerFor, userId: id };

	let teams: Array<{ id: string; name: string }> | undefined;
	let mainChangeRow: Change | undefined;

	await ctx.db.transaction(async (txRaw) => {
		const tx = txRaw as HyperIdleDb;
		if (input.teams !== undefined) {
			teams = await findOrCreateTeams(tx, input.teams, now);
			// A person is always in the global team — silently re-add it when removed.
			const globalTeam = existing.kind === "human" ? await getGlobalTeam(tx) : undefined;
			if (globalTeam && !teams.some((t) => t.id === globalTeam.id)) {
				teams = [...teams, { id: globalTeam.id, name: globalTeam.name }];
			}
			const newTeamIds = new Set(teams.map((t) => t.id));
			const oldTeamIds = new Set(existing.teamIds);
			// Read default runners BEFORE changing membership so we know if the person was the runner.
			const leavingTeamIds = [...oldTeamIds].filter((tid) => !newTeamIds.has(tid));
			const prevRunners =
				leavingTeamIds.length > 0
					? await listDefaultRunners(tx, leavingTeamIds)
					: new Map<string, string>();
			await setUserTeams(tx, id, [...newTeamIds]);
			before.teamIds = existing.teamIds;
			after.teamIds = [...newTeamIds];

			// For teams the person left, repair the default runner in case they held it.
			for (const teamId of oldTeamIds) {
				if (!newTeamIds.has(teamId)) {
					await repairDefaultRunner(tx, teamId);
					// Keys are cleared only when the leaver was the default runner — avoids
					// cancelling live agent runs when an ordinary member or agent leaves.
					if (prevRunners.get(teamId) === id) {
						await clearUnownedTeamAgentKeys(tx, teamId);
					}
					// A person's own agents leave the team with them — move them to the global team.
					if (globalTeam) {
						const ownedInLeft = await listUsers(tx, {
							ownerUserId: id,
							teamIds: [teamId],
							kind: "ai",
						});
						for (const agent of ownedInLeft) {
							await setUserTeams(tx, agent.id, [globalTeam.id]);
						}
					}
				}
			}
			// For teams the person joined, ensure there is a default runner.
			if (existing.kind === "human") {
				for (const teamId of newTeamIds) {
					if (!oldTeamIds.has(teamId)) await ensureDefaultRunner(tx, teamId, id);
				}
			}
		}

		if (input.defaultRunnerFor !== undefined) {
			const prevRunnerMap = await listDefaultRunners(tx, [input.defaultRunnerFor]);
			const prevRunnerId = prevRunnerMap.get(input.defaultRunnerFor);
			await setDefaultRunner(tx, input.defaultRunnerFor, id);
			// Clear keys only when the runner actually changed — a no-op when the same person is set again.
			if (prevRunnerId !== id) {
				await clearUnownedTeamAgentKeys(tx, input.defaultRunnerFor);
			}
		}

		const patch: Partial<NewUser> = {};
		for (const f of IDENTITY_FIELDS) {
			if (input[f] !== undefined) (patch as Record<string, unknown>)[f] = input[f];
		}
		if (Object.keys(patch).length > 0) await updateUser(tx, id, patch);
		if (PLUGIN_AGENT_FIELDS.some((f) => input[f] !== undefined && input[f] !== existing[f])) {
			await deps.onPluginPartEdited(tx, "agent", id, ctx.actor, now);
		}

		for (const e of input.edges?.add ?? []) {
			await upsertOrgEdge(tx, { fromUserId: id, mechanism: e.mechanism, target: e.target });
		}
		for (const edgeId of input.edges?.remove ?? []) {
			await deleteOrgEdge(tx, edgeId);
		}

		for (const f of input.follows?.add ?? []) {
			await insertFollow(tx, {
				id: crypto.randomUUID(),
				userId: id,
				event: f.event ?? "",
				objectId: f.objectId ?? null,
				paused: f.paused ?? false,
				createdAt: now,
				updatedAt: now,
			});
		}
		for (const change of input.follows?.change ?? []) {
			const followPatch: { paused?: boolean; updatedAt: string } = { updatedAt: now };
			if (change.paused !== undefined) followPatch.paused = change.paused;
			await updateFollow(tx, change.id, followPatch);
		}
		for (const removeId of input.follows?.remove ?? []) {
			await deleteFollow(tx, removeId);
		}

		if (appendsChange) {
			const stringified = stringifyChange({ before, after });
			mainChangeRow = await deps.changes.appendChange(tx, {
				id: crypto.randomUUID(),
				object: "user",
				objectId: id,
				kind: "changed",
				actor: ctx.actor,
				before: stringified.before,
				after: stringified.after,
				at: now,
			});
		}

		if (input.inbox) {
			if (input.inbox.seen !== undefined) await markInboxSeen(tx, id, input.inbox.seen, now);
			if (input.inbox.read !== undefined) await markInboxRead(tx, id, input.inbox.read, now);
		}
	});

	if (input.identity !== undefined) {
		await identity.upsertAgentIdentity(ctx.db, {
			agentId: id,
			title: identityTitle(existing.kind, input.name ?? existing.name),
			body: input.identity ?? "",
			updatedBy: ctx.actor,
		});
	}

	if (input.status === "retired" && existing.kind === "ai") {
		await identity.archiveChildren(ctx.db, ctx.actor, id);
	}

	// The newest key wins: the runner that asked last is where the agent lives now.
	const key = input.key === "new" ? newUserKey() : undefined;
	if (key) await giveUserKey(ctx.db, id, key);

	if (mainChangeRow) ctx.eventBus.emit(objectEvent(mainChangeRow));

	const userRow = await findUser(ctx.db, { id });
	const isSelf = id === ctx.actor;
	const data = await buildUserView(ctx, deps, userRow ?? null, isSelf);
	return { ok: true, data: key ? { ...data, key } : data };
}

// ---------------------------------------------------------------------------
// The composed action list
// ---------------------------------------------------------------------------

export function createUserActions(deps: UserActionsDeps): readonly Action[] {
	function identityPortFor(ctx: ActionContext): AgentIdentityPort {
		return createAgentIdentityPort({
			searchDocuments: deps.searchDocuments,
			editDocument: deps.editDocument,
			eventBus: ctx.eventBus as EventBus,
		});
	}

	function editUserRun(ctx: ActionContext, input: EditUserInput): Promise<Result<UserView>> {
		const pureProblems = editUserInvariants(input);
		if (pureProblems.length > 0) return Promise.resolve({ ok: false, problems: pureProblems });
		if (input.id === SYSTEM_ACTOR_ID)
			return Promise.resolve({
				ok: false,
				problems: [{ code: "system_actor", message: "HyperIdle's own voice cannot be edited." }],
			});
		const identity = identityPortFor(ctx);
		if (input.id === undefined) return createUserRun(ctx, deps, identity, input);
		return editExistingUserRun(ctx, deps, identity, input);
	}

	return [
		{ declaration: searchUsersDeclaration, run: makeSearchUsersRun(deps) } as Action,
		{ declaration: openUserDeclaration, run: makeOpenUserRun(deps) } as Action,
		{ declaration: editUserDeclaration, run: editUserRun } as Action,
	];
}
