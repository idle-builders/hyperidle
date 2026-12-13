import { z } from "zod";
import { AGENT_CATEGORIES, ORG_EDGE_MECHANISMS } from "../types.js";
import type { ActionDeclaration, Problem } from "./action.js";
import { DOCUMENT_SLOTS } from "./document.js";

export const USER_KINDS = ["human", "ai"] as const;
export type UserKind = (typeof USER_KINDS)[number];

/** Derived from the real writers — `users/src/runnable-agent.ts`. */
export const USER_STATUSES = ["active", "idle", "inactive", "retired"] as const;
export type UserStatus = (typeof USER_STATUSES)[number];

// Nine object events — vocabulary for subscriptions and edit_user's event field; event-bus/events.ts mirrors these as EVENT_TYPES members.
export const OBJECT_EVENTS = [
	"task.created",
	"task.changed",
	"thread.created",
	"thread.message",
	"thread.changed",
	"document.created",
	"document.changed",
	"user.created",
	"user.changed",
] as const;
export type ObjectEventName = (typeof OBJECT_EVENTS)[number];

/**
 * What tells a person something, in their own words — each a subscription of theirs, fired by the
 * object event it reads: a review raised for them, a message naming them, a task they started
 * ending done or stuck, and a change to something they follow (their one-object follows are heard
 * only while this one is on).
 */
export const PERSON_REASONS = [
	"review.raised_for_me",
	"mention.of_me",
	"started.done_or_stuck",
	"followed.changed",
] as const;
export type PersonReason = (typeof PERSON_REASONS)[number];

/** What a subscription can be about: an object event, or one of a person's reasons. */
export const SUBSCRIPTION_EVENTS = [...OBJECT_EVENTS, ...PERSON_REASONS] as const;
export type SubscriptionEventName = (typeof SUBSCRIPTION_EVENTS)[number];

/** Matches the `changes` table's `changes_kind_ck` check verbatim. */
export const CHANGE_KINDS = ["created", "changed", "message"] as const;
export type ChangeKind = (typeof CHANGE_KINDS)[number];

/** Matches the `changes` table's `changes_object_ck` check verbatim. */
export const CHANGE_OBJECTS = ["task", "thread", "document", "user"] as const;
export type ChangeObject = (typeof CHANGE_OBJECTS)[number];

/**
 * The wire shape of one `changes` row — `before`/`after` decoded, unlike the
 * DB row itself, which stores them as JSON text. Read by `open_user`'s
 * inbox and carried whole into a subscription's woken context.
 */
export const ChangeRowSchema = z.object({
	id: z.string(),
	object: z.enum(CHANGE_OBJECTS),
	objectId: z.string(),
	kind: z.enum(CHANGE_KINDS),
	actor: z.string(),
	before: z.record(z.string(), z.unknown()).nullable(),
	after: z.record(z.string(), z.unknown()),
	at: z.string(),
});
export type ChangeRow = z.infer<typeof ChangeRowSchema>;

// teams are every team the user is in — a person may be in several, an agent in one; edges are outgoing org_edges — the org chart needs one call.

export const UserRowSchema = z.object({
	id: z.string(),
	kind: z.enum(USER_KINDS),
	name: z.string(),
	role: z.string(),
	status: z.enum(USER_STATUSES),
	avatarUrl: z.string().nullable(),
	createdAt: z.string(),
	agentCategory: z.enum(AGENT_CATEGORIES).nullable(),
	ownerUserId: z.string().nullable(),
	/** A note on the agent, e.g. a crash count — null for a healthy row. */
	health: z.string().nullable(),
	/**
	 * Someone's craft. Applies to a human and an agent alike; clusters an
	 * agent's context bundle and nothing else — see `documents.discipline`'s
	 * own doc for the shared rule.
	 */
	discipline: z.string().nullable(),
	/** What they do, in a few words, as everyone sees it. */
	what: z.string().nullable(),
	/** True for a run row — one session of an agent program. */
	run: z.boolean().optional(),
	/** The program key this run was started from (e.g. "claude", "codex"). Null for named agents. */
	program: z.string().nullable().optional(),
	/** True when this agent currently has a key (a runner once claimed it). Never the hash itself. Use `runnerConnected` for the live state. */
	hasKey: z.boolean().optional(),
	/** True when a runner is currently connected to the server as this agent (live WS connection). */
	runnerConnected: z.boolean().optional(),
	teams: z.array(
		z.object({
			id: z.string(),
			name: z.string(),
			/** Whether this is the company-wide global team. */
			isGlobal: z.boolean(),
			/** The person currently set as default runner for this team, or null when the team has no person. */
			defaultRunnerId: z.string().nullable(),
		}),
	),
	edges: z.array(
		z.object({
			id: z.string(),
			mechanism: z.enum(ORG_EDGE_MECHANISMS),
			target: z.string(),
			/**
			 * Every user currently holding this discipline, case-insensitive —
			 * populated for `discipline` edges only, recomputed on every read,
			 * never stored. Empty for `direct`/`team` edges, where `target`
			 * already names its own resolution (a userId, a teamId).
			 */
			resolvedUserIds: z.array(z.string()),
		}),
	),
});
export type UserRow = z.infer<typeof UserRowSchema>;

export const SearchUsersInputSchema = z
	.object({
		ids: z.array(z.string()).optional(),
		kind: z.enum(USER_KINDS).optional(),
		/** Everyone in this team. */
		teamId: z.string().optional(),
		/** Case-insensitive contains. */
		name: z.string().min(1).optional(),
		ownerUserId: z.string().optional(),
		status: z.enum(USER_STATUSES).optional(),
		/** Case-insensitive exact match against a user's own `discipline`. */
		discipline: z.string().min(1).optional(),
		/** Defaults to 500 for the directory. Run-inclusive discovery returns all matches unless limited. */
		limit: z.number().int().min(1).max(500).optional(),
		/** When true, run rows are included in the results. By default runs are hidden. */
		runs: z.boolean().optional(),
	})
	.strict();
export type SearchUsersInput = z.infer<typeof SearchUsersInputSchema>;

export const searchUsers: ActionDeclaration<SearchUsersInput, UserRow[]> = {
	name: "search_users",
	sentence:
		"Search users — people and agents alike. No parameter lists everyone, name order. Filter " +
		"by kind (human or agent), team, name (contains), owner, or status.",
	input: SearchUsersInputSchema,
	output: z.array(UserRowSchema),
};

export const OpenUserInputSchema = z
	.object({
		id: z.string().min(1).optional(),
		/** Your inbox as only the rows not yet read — task_stop rows first, then oldest — what an agent's runner works through. */
		unread: z.boolean().optional(),
	})
	.strict();
export type OpenUserInput = z.infer<typeof OpenUserInputSchema>;

export const SubscriptionViewSchema = z.object({
	id: z.string(),
	event: z.enum(SUBSCRIPTION_EVENTS).nullable(),
	/** The one object it follows, or null for the event about anything the user reaches. */
	objectId: z.string().nullable(),
	schedule: z.string().nullable(),
	paused: z.boolean(),
	documentId: z.string().nullable(),
	nextRunAt: z.string().nullable(),
});
export type SubscriptionView = z.infer<typeof SubscriptionViewSchema>;

/**
 * Why an inbox row exists. A person gets `subscription` rows; an agent gets every reason it has
 * to act, and its runner works through them: a message for it, a task to work or to stop, an
 * answer to its review, or a subscription firing.
 */
export const INBOX_REASONS = [
	"subscription",
	"message",
	"task_run",
	"task_stop",
	"review_answered",
	"stop",
] as const;
export type InboxReason = (typeof INBOX_REASONS)[number];

const InboxRowViewSchema = z.object({
	id: z.string(),
	reason: z.enum(INBOX_REASONS),
	/** Null when nothing changed: a schedule fired on its own. */
	change: ChangeRowSchema.nullable(),
	subscriptionId: z.string().nullable(),
	/** The task, thread or review message the row is about. */
	objectId: z.string().nullable(),
	createdAt: z.string(),
	seenAt: z.string().nullable(),
	readAt: z.string().nullable(),
});
export type InboxRowView = z.infer<typeof InboxRowViewSchema>;

export const UserViewSchema = z.object({
	/** null only for a caller with no row — the first-run moment. */
	user: UserRowSchema.nullable(),
	/** An agent's identity, skill and rule documents; a person's About (their `agent_file`). */
	documentIds: z.array(z.object({ slot: z.enum(DOCUMENT_SLOTS), id: z.string() })),
	subscriptions: z.array(SubscriptionViewSchema),
	/** Self only: newest 50, or with `unread` the oldest 50 not yet read. */
	inbox: z.array(InboxRowViewSchema).nullable(),
	/** Only in the answer to `edit_user {key: "new"}`: the agent's new key, shown this once. */
	key: z.string().optional(),
});
export type UserView = z.infer<typeof UserViewSchema>;

export const openUser: ActionDeclaration<OpenUserInput, UserView> = {
	name: "open_user",
	sentence:
		"Open a user: name, role, kind, team, status, who they report to, their " +
		"identity and skill documents, subscriptions — and, when you open " +
		"yourself, your inbox. No id opens you.",
	input: OpenUserInputSchema,
	output: UserViewSchema,
};

const EditUserEdgesSchema = z
	.object({
		add: z
			.array(
				z.object({ mechanism: z.enum(ORG_EDGE_MECHANISMS), target: z.string().min(1) }).strict(),
			)
			.optional(),
		remove: z.array(z.string().min(1)).optional(),
	})
	.strict();

const AddSubscriptionSchema = z
	.object({
		event: z.enum(SUBSCRIPTION_EVENTS).optional(),
		/** Follow one task, thread or document: only the event about it fires. Needs `event`. */
		objectId: z.string().min(1).optional(),
		schedule: z.string().min(1).optional(),
		/** What it makes an agent do, as a document; `""` makes the document empty, to be written next. */
		prompt: z.string().nullable().optional(),
		/** The name of what it does — the title of its prompt document. */
		title: z.string().min(1).optional(),
		paused: z.boolean().optional(),
	})
	.strict();
export type AddSubscriptionInput = z.infer<typeof AddSubscriptionSchema>;

const ChangeSubscriptionSchema = z
	.object({
		id: z.string().min(1),
		event: z.enum(SUBSCRIPTION_EVENTS).optional(),
		schedule: z.string().min(1).optional(),
		prompt: z.string().nullable().optional(),
		paused: z.boolean().optional(),
	})
	.strict();

const EditUserSubscriptionsSchema = z
	.object({
		add: z.array(AddSubscriptionSchema).optional(),
		change: z.array(ChangeSubscriptionSchema).optional(),
		remove: z.array(z.string().min(1)).optional(),
	})
	.strict();

const EditUserInboxSchema = z
	.object({
		seen: z.union([z.literal("all"), z.array(z.string().min(1))]).optional(),
		read: z.array(z.string().min(1)).optional(),
	})
	.strict();

export const EditUserInputSchema = z
	.object({
		/** Absent ⇒ create. Present ⇒ edit. */
		id: z.string().min(1).optional(),
		/** Create-only. */
		kind: z.enum(USER_KINDS).optional(),
		name: z.string().optional(),
		role: z.string().optional(),
		/** Someone's craft. Explicit only — never inherited. `null` clears it. */
		discipline: z.string().nullable().optional(),
		/** What they do, in a few words. `null` clears it. */
		what: z.string().nullable().optional(),
		avatarUrl: z.string().nullable().optional(),
		status: z.enum(USER_STATUSES).optional(),
		health: z.string().nullable().optional(),
		/** Every team this user is in, by name — each found (oldest) or created. Replaces the whole list. */
		teams: z.array(z.string().min(1)).optional(),
		/** Create-only, agents. */
		ownerUserId: z.string().min(1).optional(),
		/** Create-only, agents; default: owned → "individual", else "team". */
		agentCategory: z.enum(AGENT_CATEGORIES).optional(),
		/** Create-only, agents: marks this as a run row (one session of a program). Refused for kind 'human'. */
		run: z.boolean().optional(),
		/**
		 * Who an agent is, or a person's About: their `agent_file` document. Makes it with this text
		 * when there is none yet; never overwrites one that exists — that is edited as a document.
		 */
		identity: z.string().nullable().optional(),
		edges: EditUserEdgesSchema.optional(),
		subscriptions: EditUserSubscriptionsSchema.optional(),
		inbox: EditUserInboxSchema.optional(),
		/** An agent only: a fresh key, returned once. The agent's older key stops working. */
		key: z.literal("new").optional(),
		/**
		 * Move the default runner of a team to this person (the person being edited).
		 * The actor must be a member of that team; the target must be a person (kind human) in that team.
		 * Setting it on one member moves it off whoever held it before.
		 */
		defaultRunnerFor: z.string().min(1).optional(),
	})
	.strict();
export type EditUserInput = z.infer<typeof EditUserInputSchema>;

export const editUser: ActionDeclaration<EditUserInput, UserView> = {
	name: "edit_user",
	sentence:
		"Write a user, new or existing: no id creates — a person, or an agent, owned by a person " +
		"or not. Name, role, teams (by name — created if they do not exist; a person may be in " +
		"several, an agent in exactly one), status, who they report " +
		"to, subscriptions added, changed, paused or removed, inbox rows marked read, a fresh key for an agent.",
	input: EditUserInputSchema,
	output: UserViewSchema,
};

export const USER_ACTIONS = {
	search_users: searchUsers,
	open_user: openUser,
	edit_user: editUser,
} as const;

// Pure invariants — DB-dependent problems (not_found, unknown_actor, etc.) belong in edit_user.run, not here.

const BELONGING_REQUIRED: Problem = {
	code: "belonging_required",
	message: "Every user is in at least one team — name one.",
	path: "teams",
};

const AGENT_ONE_TEAM: Problem = {
	code: "agent_one_team",
	message: "An agent is in exactly one team.",
	path: "teams",
};

/** Who a team-membership check is about, once `edit_user.run` has read what the input alone cannot say. */
export interface TeamMembershipSubject {
	readonly kind: string;
	/** The teams the user is in after this edit. */
	readonly teams: readonly string[];
	/** An owned agent's owner's teams; `null` for a person or an agent no one owns. */
	readonly ownerTeams: readonly string[] | null;
}

/** `belonging_required`, `agent_one_team`, `agent_team_not_owners` — every user is in at
 * least one team, an agent in exactly one, and an owned agent only in one of its owner's. */
export function teamMembershipProblems(subject: TeamMembershipSubject): Problem[] {
	const teams = new Set(subject.teams);
	if (teams.size === 0) return [BELONGING_REQUIRED];
	if (subject.kind === "ai" && teams.size > 1) return [AGENT_ONE_TEAM];
	const ownerTeams = subject.ownerTeams;
	if (ownerTeams !== null && ![...teams].every((t) => ownerTeams.includes(t))) {
		return [
			{
				code: "agent_team_not_owners",
				message: "An owned agent is in one of its owner's teams.",
				path: "teams",
			},
		];
	}
	return [];
}

/** `kind_required`, `name_required`, `belonging_required`, `agent_one_team`,
 * `person_has_no_owner`, `agent_fields_for_agents` — only meaningful on a create (no `id`). */
function createUserInvariants(input: EditUserInput): Problem[] {
	const problems: Problem[] = [];
	if (input.kind === undefined) {
		problems.push({
			code: "kind_required",
			message: "Say whether this is a person or an agent.",
			path: "kind",
		});
	}
	if (input.name === undefined || input.name.trim().length === 0) {
		problems.push({ code: "name_required", message: "A user needs a name.", path: "name" });
	}
	if (input.teams === undefined || input.teams.length === 0) problems.push(BELONGING_REQUIRED);
	if (input.kind === "ai" && new Set(input.teams).size > 1) problems.push(AGENT_ONE_TEAM);
	if (input.kind === "human" && input.ownerUserId !== undefined) {
		problems.push({
			code: "person_has_no_owner",
			message: "A person is not owned by anyone.",
			path: "ownerUserId",
		});
	}
	if (input.kind === "human" && input.agentCategory !== undefined) {
		problems.push({
			code: "agent_fields_for_agents",
			message: "Category belongs to an agent, not a person.",
			path: "agentCategory",
		});
	}
	if (input.kind === "human" && input.run) {
		problems.push({
			code: "run_for_agents",
			message: "Only an agent can be a run.",
			path: "run",
		});
	}
	return problems;
}

/** `name_required`, `kind_is_create_only`, `owner_is_create_only`, `key_alone` — only meaningful on an edit (`id` given). */
function editExistingUserInvariants(input: EditUserInput): Problem[] {
	const problems: Problem[] = [];
	if (input.name !== undefined && input.name.trim().length === 0) {
		problems.push({ code: "name_required", message: "A user needs a name.", path: "name" });
	}
	if (input.teams !== undefined && input.teams.length === 0) problems.push(BELONGING_REQUIRED);
	if (input.kind !== undefined) {
		problems.push({
			code: "kind_is_create_only",
			message: "A user's kind cannot change after it is created.",
			path: "kind",
		});
	}
	if (input.ownerUserId !== undefined) {
		problems.push({
			code: "owner_is_create_only",
			message: "An agent's owner cannot change after it is created.",
			path: "ownerUserId",
		});
	}
	if (input.key !== undefined) {
		// A key refresh is atomic: mixing it with other changes risks saving the new key but failing
		// another field, leaving the caller with a dead key and no way to recover it.
		const { id: _id, key: _key, ...rest } = input;
		if (Object.values(rest).some((v) => v !== undefined)) {
			problems.push({
				code: "key_alone",
				message: "A key refresh cannot be combined with other changes.",
				path: "key",
			});
		}
	}
	return problems;
}

/** `event_or_schedule` — exactly one per added subscription. */
function subscriptionInvariants(input: EditUserInput): Problem[] {
	const problems: Problem[] = [];
	for (const subscription of input.subscriptions?.add ?? []) {
		const hasEvent = subscription.event !== undefined;
		const hasSchedule = subscription.schedule !== undefined;
		if (hasEvent === hasSchedule) {
			problems.push({
				code: "event_or_schedule",
				message: "A subscription fires on exactly one of an event or a schedule.",
				path: "subscriptions",
			});
		}
		if (subscription.objectId !== undefined && !hasEvent) {
			problems.push({
				code: "follow_needs_event",
				message: "Following one object needs the event to hear about it.",
				path: "subscriptions",
			});
		} else if (
			subscription.objectId !== undefined &&
			(PERSON_REASONS as readonly string[]).includes(subscription.event ?? "")
		) {
			problems.push({
				code: "follow_needs_object_event",
				message: "Following one object needs an event about objects, not a reason.",
				path: "subscriptions",
			});
		}
	}
	return problems;
}

export function editUserInvariants(input: EditUserInput): Problem[] {
	const isCreate = input.id === undefined;
	return [
		...(isCreate ? createUserInvariants(input) : editExistingUserInvariants(input)),
		...subscriptionInvariants(input),
	];
}
