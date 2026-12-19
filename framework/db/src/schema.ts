import type {
	PluginSourceKind,
	PluginState,
	StoredPluginContributionKind,
} from "@hyperidle/domain-model";
import { sql } from "drizzle-orm";
import {
	type AnyPgColumn,
	boolean,
	check,
	index,
	integer,
	pgTable,
	primaryKey,
	text,
	uniqueIndex,
} from "drizzle-orm/pg-core";

// Run tables (sessions, agent_session_requests, review_sessions, agent_run_config) and
// connections tables (service_connections, service_connection_withholds) live in
// @hyperidle/runner-db — they are owned by the runner process, not the server.

// --- Core tables ---

export const teams = pgTable(
	"teams",
	{
		id: text("id").primaryKey(),
		name: text("name").notNull(),
		createdAt: text("created_at").notNull(),
		/** Exactly one team per company is the global team: everyone is in it. The oldest team is global. */
		isGlobal: boolean("is_global").notNull().default(false),
	},
	(table) => [uniqueIndex("teams_one_global_uq").on(table.isGlobal).where(sql`is_global = TRUE`)],
);

export const users = pgTable("users", {
	id: text("id").primaryKey(),
	/** "human" | "ai" */
	kind: text("kind").notNull().default("ai"),
	name: text("name").notNull(),
	role: text("role").notNull(),
	status: text("status").notNull(),
	/** Null for AI users. */
	avatarUrl: text("avatar_url"),
	createdAt: text("created_at").notNull(),
	/** Agent category — team | individual. Null for human users and system users. */
	agentCategory: text("agent_category"),
	/** The person an agent works for. Null for a person and for an agent no one owns. */
	ownerUserId: text("owner_user_id").references((): AnyPgColumn => users.id, {
		onDelete: "set null",
	}),
	health: text("health"),
	// @lore: discipline — an open craft string on a human or agent, matched case-insensitively; it clusters a context bundle, never gates access (`role` does).
	discipline: text("discipline"),
	/** What they do, in a few words, as everyone sees it. Never access: that is `role`. */
	what: text("what"),
	/** A person's unique id on a shared backend. Null for agents and a laptop's one person. */
	email: text("email").unique(),
	/** sha256 of the user's own key — every request carrying that key is them. An agent's runner holds the agent's. */
	keyHash: text("key_hash").unique(),
	/** True for a run row — one session of an agent program, hidden from listings unless requested by id or runs:true. */
	run: boolean("run").notNull().default(false),
	/** The program key this run was started from (e.g. "claude", "codex"). Null for named agents. */
	program: text("program"),
});

/**
 * Which teams a user is in. A person may be in several; an agent in exactly
 * one, and an owned agent's team is one of its owner's (`edit_user` keeps
 * both rules). A team is a name only — see `teams`.
 */
export const userTeams = pgTable(
	"user_teams",
	{
		userId: text("user_id")
			.notNull()
			.references(() => users.id, { onDelete: "cascade" }),
		teamId: text("team_id")
			.notNull()
			.references(() => teams.id, { onDelete: "restrict" }),
		/** Exactly one member per team is the default runner: they auto-take that team's unowned agents. */
		isDefaultRunner: boolean("is_default_runner").notNull().default(false),
	},
	(table) => [
		primaryKey({ columns: [table.userId, table.teamId] }),
		index("user_teams_team_idx").on(table.teamId),
		// @lore: partial unique index — only one default runner per team allowed, enforced at DB level
		uniqueIndex("user_teams_default_runner_uq")
			.on(table.teamId)
			.where(sql`${table.isDefaultRunner} = TRUE`),
	],
);

// --- Process primitives ---

export const tasks = pgTable(
	"tasks",
	{
		id: text("id").primaryKey(),
		/**
		 * The task tree. NULL means a root task.
		 * Self-FK needs the explicit `AnyPgColumn` return type or TypeScript cannot infer the circular reference.
		 * ON DELETE RESTRICT — killing a subtree is a domain operation with an audit trail, never a silent row disappearance.
		 */
		parentTaskId: text("parent_task_id").references((): AnyPgColumn => tasks.id, {
			onDelete: "restrict",
		}),
		teamId: text("team_id")
			.notNull()
			.references(() => teams.id, { onDelete: "restrict" }),
		ownerAgentId: text("owner_agent_id").references(() => users.id, { onDelete: "restrict" }),
		title: text("title").notNull(),
		description: text("description"),
		/** `html` makes the description an app; see FORMATS in domain-model. */
		descriptionFormat: text("description_format").notNull().default("markdown"),
		/** JSON array of DoneWhenLine objects. */
		doneWhen: text("done_when").notNull().default("[]"),
		state: text("state").notNull(),
		dependencies: text("dependencies"),
		threadId: text("thread_id")
			.notNull()
			.references(() => threads.id, { onDelete: "restrict" }),
		notes: text("notes"),
		createdAt: text("created_at").notNull(),
		updatedAt: text("updated_at").notNull(),
		/** Task outcome verdict. Closed enum: met|met_with_rework|partially_met|not_met. Null = not evaluated. */
		outcomeVerdict: text("outcome_verdict"),
		/** Free-text explanation of the task outcome. */
		outcomeSummary: text("outcome_summary"),
		/** ISO 8601 timestamp when the task outcome was last recorded. */
		outcomeRecordedAt: text("outcome_recorded_at"),
		/** User ID of the actor who last recorded the task outcome. */
		outcomeRecordedBy: text("outcome_recorded_by"),
		/**
		 * Accumulated TokenUsage actuals for THIS task's own sessions.
		 * Ancestors are never written — a subtree total is summed at read time, so there is no rollup column to drift.
		 */
		tokensActualJson: text("tokens_actual_json"),
		/** Provenance — the document this task was promoted from. RESTRICT so provenance outlives a convenience delete. */
		sourceDocumentId: text("source_document_id").references(() => documents.id, {
			onDelete: "restrict",
		}),
		/** Set when the task reaches `done`. */
		completedAt: text("completed_at"),
		/**
		 * Display order among siblings. Defaults to creation order; ties break on `createdAt` then `id`.
		 *
		 */
		position: integer("position").notNull().default(0),
		/** JSON array of Reason objects (decisions and assumptions). */
		reasons: text("reasons").notNull().default("[]"),
		/** A person paused it, and every part not done with it: "hold" or "stopped". The state stays as it was. */
		paused: text("paused"),
		/** Who started it: whoever made it. */
		startedBy: text("started_by").references(() => users.id, { onDelete: "set null" }),
		/** The workflow whose step made it; a removed workflow leaves the task as it is. */
		workflowId: text("workflow_id").references((): AnyPgColumn => workflows.id, {
			onDelete: "set null",
		}),
		/** The step that made it: its "step finished" event is this task changing state. */
		workflowStepId: text("workflow_step_id").references((): AnyPgColumn => workflowSteps.id, {
			onDelete: "set null",
		}),
		/** The review card the task waits on: only a verdict on it moves the task. */
		reviewMessageId: text("review_message_id"),
		/** Set when a person archives a done task out of the open list. */
		archivedAt: text("archived_at"),
	},
	(table) => [
		check("tasks_paused_ck", sql`${table.paused} IS NULL OR ${table.paused} IN ('hold','stopped')`),
		index("tasks_parent_task_id_idx").on(table.parentTaskId),
		index("tasks_team_id_idx").on(table.teamId),
		// no index on state — too few distinct values to be selective
	],
);

// @lore: taskDispatchAttempts — task ID alone can't identify retries or handoffs; each dispatch is durable so replay reuses it without suppressing later attempts
export const taskDispatchAttempts = pgTable(
	"task_dispatch_attempts",
	{
		id: text("id").primaryKey(),
		taskId: text("task_id")
			.notNull()
			.references(() => tasks.id, { onDelete: "restrict" }),
		occasion: text("occasion").notNull(),
		agentId: text("agent_id")
			.notNull()
			.references(() => users.id, { onDelete: "restrict" }),
		ordinal: integer("ordinal").notNull(),
		status: text("status").notNull().default("requested"),
		createdAt: text("created_at").notNull(),
		updatedAt: text("updated_at").notNull(),
	},
	(table) => [
		uniqueIndex("task_dispatch_attempts_task_ordinal_uq").on(table.taskId, table.ordinal),
		index("task_dispatch_attempts_status_idx").on(table.status, table.createdAt),
		check(
			"task_dispatch_attempts_occasion_ck",
			sql`${table.occasion} in ('accepted','retry','owner_handoff','restart')`,
		),
		check(
			"task_dispatch_attempts_status_ck",
			sql`${table.status} in ('requested','running','completed','failed','cancelled')`,
		),
	],
);

/**
 * the event log the action mechanism writes to, once per touched
 * object, in the same transaction as the write. Not an audit control and
 * adds no gate — the source for follows, workflows and the UI stream. `before`/`after` hold only the fields that
 * differ (plus `id`), not the whole row.
 */
export const changes = pgTable(
	"changes",
	{
		id: text("id").primaryKey(),
		object: text("object").notNull(),
		objectId: text("object_id").notNull(),
		kind: text("kind").notNull(),
		actor: text("actor")
			.notNull()
			.references(() => users.id, { onDelete: "restrict" }),
		before: text("before"),
		after: text("after").notNull(),
		at: text("at").notNull(),
	},
	(table) => [
		index("changes_object_idx").on(table.object, table.objectId, table.at),
		index("changes_at_idx").on(table.at),
		check("changes_object_ck", sql`${table.object} in ('task','thread','document','user')`),
		// `message` is its own kind of change — a post is not a rename, and `objectId` stays the THREAD id (never a message id), so a thread's history reads with one `listChanges({object:'thread', objectId})`
		check("changes_kind_ck", sql`${table.kind} in ('created','changed','message')`),
	],
);

// --- Messaging (Thread primitive) ---

export const threads = pgTable(
	"threads",
	{
		id: text("id").primaryKey(),
		hostKind: text("host_kind").notNull(),
		hostId: text("host_id").notNull(),
		initiatorId: text("initiator_id").notNull(),
		participants: text("participants").notNull(),
		pinned: boolean("pinned").notNull().default(false),
		/** Display order for pinned conversations in My order; ties break on `lastActiveAt`. */
		position: integer("position").notNull().default(0),
		resolvedAt: text("resolved_at"),
		lastActiveAt: text("last_active_at").notNull(),
		createdAt: text("created_at").notNull(),
		/**
		 * Dedup key for direct (2-participant) threads only.
		 * Format: `${hostKind}:${hostId}:${sortedParticipants.join(",")}`
		 * NULL for group/feed/host-scoped threads — they are never deduped.
		 * The partial unique index (WHERE direct_key IS NOT NULL) enforces
		 * one row per direct identity under concurrency.
		 *
		 * directKey is nullable and not backfilled; existing duplicate threads are not merged.
		 * The assistant thread (host=user, hostId===senderId, participant=ast-<userId>) is exempt (directKey=null).
		 */
		directKey: text("direct_key"),
		/**
		 * The stored title; `null` means "use the computed ladder's answer".
		 */
		title: text("title"),
		/** Soft delete. Hidden from search/open; never `DELETE`d. */
		deletedAt: text("deleted_at"),
	},
	(table) => [
		index("threads_host_idx").on(table.hostKind, table.hostId, table.lastActiveAt),
		index("threads_initiator_idx").on(table.initiatorId, table.lastActiveAt),
		// Partial unique index — only for direct (DM) threads.
		// WHERE clause prevents group/host-scoped threads from colliding.
		uniqueIndex("threads_direct_key_uq")
			.on(table.directKey)
			.where(sql`${table.directKey} IS NOT NULL`),
	],
);

export const messages = pgTable(
	"messages",
	{
		id: text("id").primaryKey(),
		senderId: text("sender_id")
			.notNull()
			.references(() => users.id, { onDelete: "restrict" }),
		threadId: text("thread_id")
			.notNull()
			.references(() => threads.id, { onDelete: "restrict" }),
		type: text("type").notNull(),
		payload: text("payload").notNull(),
		clientKey: text("client_key").notNull(),
		deletedAt: text("deleted_at"),
		redactedAt: text("redacted_at"),
		resolvedAt: text("resolved_at"),
		createdAt: text("created_at").notNull(),
	},
	(table) => [
		index("messages_thread_id_idx").on(table.threadId, table.createdAt),
		uniqueIndex("messages_idempotency_uq").on(table.threadId, table.senderId, table.clientKey),
		index("messages_unresolved_idx").on(table.threadId, table.resolvedAt),
	],
);

// --- Org chart edges ---

/**
 * OrgChart edges: defines review-routing relationships between human users and
 * AI users / roles / teams.
 *
 * @lore: mechanism — open vocabulary like `users.discipline`; an edge keyed on a stale value breaks, the accepted cost of free text.
 */
export const orgEdges = pgTable(
	"org_edges",
	{
		id: text("id").primaryKey(),
		fromUserId: text("from_user_id")
			.notNull()
			.references(() => users.id, { onDelete: "cascade" }),
		mechanism: text("mechanism").notNull(),
		target: text("target").notNull(),
		createdAt: text("created_at").notNull(),
	},
	(table) => [
		uniqueIndex("org_edges_unique").on(table.fromUserId, table.mechanism, table.target),
		index("org_edges_from_user_idx").on(table.fromUserId),
	],
);

// --- Workflows, follows, and inbox ---

/** A team's chain of routines: a name over its steps. */
export const workflows = pgTable(
	"workflows",
	{
		id: text("id").primaryKey(),
		teamId: text("team_id")
			.notNull()
			.references(() => teams.id, { onDelete: "cascade" }),
		name: text("name").notNull(),
		paused: boolean("paused").notNull().default(false),
		createdAt: text("created_at").notNull(),
		updatedAt: text("updated_at").notNull(),
	},
	(table) => [index("workflows_team_idx").on(table.teamId)],
);

/**
 * One step of a workflow — a routine: a trigger, a who and (in its prompt document) what it is
 * told. Each firing makes a task as SYSTEM_ACTOR_ID. No event and no schedule: it starts by hand.
 */
export const workflowSteps = pgTable(
	"workflow_steps",
	{
		id: text("id").primaryKey(),
		workflowId: text("workflow_id")
			.notNull()
			.references(() => workflows.id, { onDelete: "cascade" }),
		position: integer("position").notNull(),
		/** JSON: StepWho. */
		who: text("who").notNull(),
		/** One of the nine object events. */
		event: text("event"),
		/** JSON: WorkflowFilter {objectId?, state?, step?} */
		filter: text("filter"),
		/** Cron expression. */
		schedule: text("schedule"),
		nextRunAt: text("next_run_at"),
		createdAt: text("created_at").notNull(),
		updatedAt: text("updated_at").notNull(),
	},
	(table) => [
		index("workflow_steps_workflow_idx").on(table.workflowId, table.position),
		check("workflow_steps_trigger_ck", sql`${table.event} IS NULL OR ${table.schedule} IS NULL`),
		check(
			"workflow_steps_next_run_ck",
			sql`${table.nextRunAt} IS NULL OR ${table.schedule} IS NOT NULL`,
		),
		check(
			"workflow_steps_event_ck",
			sql`${table.event} IS NULL OR ${table.event} IN (
				'task.created', 'task.changed',
				'thread.created', 'thread.message', 'thread.changed',
				'document.created', 'document.changed',
				'user.created', 'user.changed'
			)`,
		),
	],
);

/** A person's notification rule: hear this event (optionally about one object). */
export const follows = pgTable(
	"follows",
	{
		id: text("id").primaryKey(),
		userId: text("user_id")
			.notNull()
			.references(() => users.id, { onDelete: "cascade" }),
		event: text("event").notNull(),
		/** The one task, thread or document this follows; null hears the event about anything the person reaches. */
		objectId: text("object_id"),
		paused: boolean("paused").notNull().default(false),
		createdAt: text("created_at").notNull(),
		updatedAt: text("updated_at").notNull(),
	},
	(table) => [
		index("follows_user_idx").on(table.userId),
		index("follows_event_idx").on(table.event),
		check(
			"follows_event_ck",
			sql`${table.event} IN (
				'task.created', 'task.changed',
				'thread.created', 'thread.message', 'thread.changed',
				'document.created', 'document.changed',
				'user.created', 'user.changed',
				'review.raised_for_me', 'mention.of_me', 'started.done_or_stuck', 'followed.changed'
			)`,
		),
		check(
			"follows_object_ck",
			sql`${table.objectId} IS NULL OR ${table.event} NOT IN ('review.raised_for_me', 'mention.of_me', 'started.done_or_stuck', 'followed.changed')`,
		),
	],
);

/**
 * A reason for a person or an agent to look at something. A person's rows come from their
 * follows; an agent's rows are every reason it has to act, which its runner reads.
 */
export const inbox = pgTable(
	"inbox",
	{
		id: text("id").primaryKey(),
		userId: text("user_id")
			.notNull()
			.references(() => users.id, { onDelete: "cascade" }),
		reason: text("reason").notNull(),
		/** Null when nothing changed: a schedule fires on its own. */
		changeId: text("change_id").references(() => changes.id, { onDelete: "cascade" }),
		followId: text("follow_id").references(() => follows.id, {
			onDelete: "cascade",
		}),
		/** The task, thread or review message the row is about. */
		objectId: text("object_id"),
		/** The same wake twice is one row. */
		key: text("key").notNull(),
		seenAt: text("seen_at"),
		readAt: text("read_at"),
		createdAt: text("created_at").notNull(),
	},
	(table) => [
		uniqueIndex("inbox_user_key_uq").on(table.userId, table.key),
		index("inbox_user_unread_idx")
			.on(table.userId, table.createdAt)
			.where(sql`${table.readAt} IS NULL`),
		check(
			"inbox_reason_ck",
			sql`${table.reason} IN ('follow', 'message', 'task_run', 'task_stop', 'review_answered', 'stop')`,
		),
	],
);

// --- Documents ---

// Four real usage columns (readCount, lastReadAt, sessionUseCount, lastUsedAt) are never written by edit_document and never in a changes row.
export const documents = pgTable(
	"documents",
	{
		id: text("id").primaryKey(),
		// scope_kind + scope_id: every document knows where it belongs; default "factory" preserves existing rows
		scopeKind: text("scope_kind").notNull().default("factory"),
		scopeId: text("scope_id"),
		title: text("title").notNull(),
		body: text("body").notNull(),
		format: text("format").notNull(),
		status: text("status").notNull(),
		version: integer("version").notNull().default(1),
		/**
		 * Determines where context assembly materialises this document in the session sandbox.
		 *
		 * - ordinary: knowledge/... files, exactly as before (default).
		 * - skill: a SKILL.md in the harness skills directory (e.g. .claude/skills/<title>/SKILL.md).
		 * - rule: knowledge/rules/ — always-present rules for the agent.
		 * - agent_file: AGENTS.md-shaped content, only for the bound agent.
		 *   Binding: parentKind='agent', parentId=agentId (see below).
		 * - prompt: the run's instruction — never materialised as a sandbox file.
		 *
		 * Default 'ordinary' — all existing rows keep their current behaviour.
		 */
		slot: text("slot").notNull().default("ordinary"),
		parentKind: text("parent_kind"),
		parentId: text("parent_id"),
		position: integer("position").notNull().default(0),
		/** Ranking signal, read only by `session-documents.ts`. */
		confidence: text("confidence"),
		/** `{tags:[…]}` — read only by `session-documents.ts`'s tag match. */
		meta: text("meta"),
		// Usage counters. Never written by `edit_document`, never in a `changes` row.
		readCount: integer("read_count").notNull().default(0),
		lastReadAt: text("last_read_at"),
		sessionUseCount: integer("session_use_count").notNull().default(0),
		lastUsedAt: text("last_used_at"),
		updatedBy: text("updated_by").notNull(),
		createdAt: text("created_at").notNull(),
		updatedAt: text("updated_at").notNull(),
		// @lore: discipline — who a document is for; clusters a context bundle only, never hides it in the document view. `agent_file` never carries one.
		discipline: text("discipline"),
		/** One emoji, shown in the tree and before the title. */
		icon: text("icon"),
	},
	(table) => [
		index("doc_scope_idx").on(table.scopeKind, table.scopeId),
		index("doc_status_idx").on(table.status),
		index("doc_updated_desc_idx").on(table.updatedAt),
		index("doc_slot_idx").on(table.slot),
		check(
			"doc_slot_ck",
			sql`${table.slot} IN ('ordinary', 'skill', 'rule', 'agent_file', 'prompt')`,
		),
		index("doc_parent_idx").on(table.parentKind, table.parentId),
		// The ordered-children read: every ordinary child of one parent, by
		// position. Non-partial (unlike doc_parent_slot_uq below) — the tree
		// read walks ordinary children just as often as it resolves a named slot.
		index("doc_parent_position_idx").on(table.parentKind, table.parentId, table.position),
		// One document per named slot per parent — a workflow's prompt, an
		// agent's identity. `slot <> 'ordinary'` leaves a parent free to hold
		// many ordinary children (the nested-document tree), and Postgres
		// treats NULLs as distinct by default, so unparented rows never collide.
		uniqueIndex("doc_parent_slot_uq")
			.on(table.parentKind, table.parentId, table.slot)
			.where(sql`${table.slot} <> 'ordinary'`),
		// The decay search: `unusedSince` + `sort:"least_used"` both lead with this.
		index("doc_last_used_idx").on(table.lastUsedAt),
		check(
			"doc_parent_kind_ck",
			sql`${table.parentKind} IS NULL OR ${table.parentKind} IN ('document', 'task', 'thread', 'agent', 'workflow')`,
		),
		check(
			"doc_parent_pair_ck",
			sql`(${table.parentKind} IS NULL AND ${table.parentId} IS NULL) OR (${table.parentKind} IS NOT NULL AND ${table.parentId} IS NOT NULL)`,
		),
		// `SCOPES_REQUIRING_ID` (`@hyperidle/domain-model`) is exactly {team};
		// `user` legitimately carries a scope_id too (the bound agent's id), but
		// `factory` never does. Made unrepresentable, not just true today —
		// migration 0080 broke this silently for months by rewriting scope_kind
		// to 'factory' on every practice row without clearing scope_id, and the
		// factory fetch (`scope_kind='factory' AND scope_id IS NULL`) skipped
		// every one of them.
		check(
			"doc_factory_scope_id_ck",
			sql`${table.scopeKind} <> 'factory' OR ${table.scopeId} IS NULL`,
		),
		// @lore: doc_agent_file_parent_ck — `parent_kind = 'agent'` alone passes a NULL row under three-valued logic; the explicit `IS NOT NULL` forces it to FALSE.
		check(
			"doc_agent_file_parent_ck",
			sql`${table.slot} <> 'agent_file' OR (${table.parentKind} IS NOT NULL AND ${table.parentKind} = 'agent')`,
		),
	],
);

// Produced content ("artifacts") is a document whose parent is the task or the
// conversation that produced it — no separate artifact table.

// --- Server config ---

// --- Plugins: one row per install, and what each install contributed ---

export const plugins = pgTable(
	"plugins",
	{
		/**
		 * The install id: one row per install, so two teams each hold their
		 * own install of one plugin. The manifest name for a factory install,
		 * `<name>@<teamId>` for a team install (a manifest name never contains
		 * `@`). Child rows follow a renamed id by `ON UPDATE CASCADE`.
		 */
		id: text("id").primaryKey(),
		/** The manifest name; unique per scope and team (`plugins_name_scope_uq`). */
		name: text("name").notNull(),
		version: text("version").notNull(),
		state: text("state").$type<PluginState>().notNull(),
		scopeKind: text("scope_kind").$type<"team">().notNull().default("team"),
		scopeTeamId: text("scope_team_id").notNull(),
		/**
		 * Absolute path to the plugin's persistent install directory.
		 * Null for plugins with only URL-based MCP servers (no local files needed).
		 * When present, used to expand ${PLUGIN_ROOT} in MCP server args/env/cwd
		 * at session materialisation time.
		 */
		installPath: text("install_path"),
		/** Where it was added from; `sourceAddress` is the folder, repository URL or zip path as given, or the manifest name for a bundled one. */
		sourceKind: text("source_kind").$type<PluginSourceKind>().notNull(),
		sourceAddress: text("source_address").notNull(),
		/** The manifest's description, as of the last install. */
		description: text("description"),
		/** Who added it; null only for an install made before this was kept. */
		installedBy: text("installed_by"),
		installedAt: text("installed_at").notNull(),
		updatedAt: text("updated_at").notNull(),
		disabledAt: text("disabled_at"),
		removedAt: text("removed_at"),
	},
	(table) => [
		check("plugins_state_ck", sql`${table.state} IN ('enabled', 'disabled', 'removed')`),
		check("plugins_scope_kind_ck", sql`${table.scopeKind} IN ('team')`),
		check(
			"plugins_source_kind_ck",
			sql`${table.sourceKind} IN ('folder', 'git', 'zip', 'bundled')`,
		),
		uniqueIndex("plugins_name_scope_uq").on(table.name, table.scopeKind, table.scopeTeamId),
	],
);

/**
 * What a plugin contributed, and whether the person has since taken it over.
 *
 * `detachedAt` set: a person edited this contribution, so a reinstall must not
 * overwrite their version.
 */
export const pluginContributions = pgTable(
	"plugin_contributions",
	{
		id: text("id").primaryKey(),
		pluginId: text("plugin_id")
			.notNull()
			.references(() => plugins.id, { onDelete: "cascade", onUpdate: "cascade" }),
		/** Which table `entityId` points into. */
		kind: text("kind").$type<StoredPluginContributionKind>().notNull(),
		/** The contributed row's primary key, in the table `kind` names. */
		entityId: text("entity_id").notNull(),
		/** Set when a person edited this contribution; a reinstall leaves their version alone. */
		detachedAt: text("detached_at"),
		/** Who made that edit. */
		detachedBy: text("detached_by"),
		createdAt: text("created_at").notNull(),
	},
	(table) => [
		// One plugin cannot contribute the same row twice, and reinstall is an
		// upsert on this key.
		uniqueIndex("plugin_contributions_plugin_kind_entity_uq").on(
			table.pluginId,
			table.kind,
			table.entityId,
		),
		// "Everything this plugin contributed" — the lifecycle's only read.
		index("plugin_contributions_plugin_idx").on(table.pluginId),
		// "Which plugin owns this row" — the provenance badge's read.
		index("plugin_contributions_entity_idx").on(table.kind, table.entityId),
		// Matches stored kinds only; mcp_server is synthesised from mcp.json, never persisted.
		check("plugin_contributions_kind_ck", sql`${table.kind} IN ('agent', 'workflow', 'document')`),
	],
);

// --- Server-side session mirror ---

/**
 * The server's record of each runner session. The runner reports it via edit_session;
 * the team sees handover notes and agent working status from here.
 * Owned by @hyperidle/session.
 */
export const agentSessions = pgTable(
	"agent_sessions",
	{
		/** The runner's own session id. */
		id: text("id").primaryKey(),
		agentId: text("agent_id")
			.notNull()
			.references(() => users.id, { onDelete: "restrict" }),
		taskId: text("task_id").references(() => tasks.id, { onDelete: "restrict" }),
		threadId: text("thread_id").references(() => threads.id, { onDelete: "restrict" }),
		state: text("state").notNull(),
		outcome: text("outcome"),
		/** Which attempt on this task/thread this session represents. */
		attempt: integer("attempt").notNull().default(1),
		failureReason: text("failure_reason"),
		handoverNotes: text("handover_notes"),
		queuedAt: text("queued_at"),
		startedAt: text("started_at"),
		endedAt: text("ended_at"),
		receivedReportIds: text("received_report_ids").array().notNull().default(sql`'{}'::text[]`),
	},
	(table) => [
		index("agent_sessions_agent_id_idx").on(table.agentId),
		index("agent_sessions_task_id_idx").on(table.taskId),
		index("agent_sessions_thread_id_idx").on(table.threadId),
		index("agent_sessions_state_idx").on(table.state),
		check("agent_sessions_state_ck", sql`${table.state} IN ('queued','running','ended')`),
		check(
			"agent_sessions_outcome_ck",
			sql`${table.outcome} IS NULL OR ${table.outcome} IN ('completed','failed','stopped','paused')`,
		),
	],
);

// --- Inferred types ---

export type Team = typeof teams.$inferSelect;

export type User = typeof users.$inferSelect;
export type NewUser = typeof users.$inferInsert;

export type Workflow = typeof workflows.$inferSelect;
export type NewWorkflow = typeof workflows.$inferInsert;
export type WorkflowStepRow = typeof workflowSteps.$inferSelect;
export type NewWorkflowStep = typeof workflowSteps.$inferInsert;

export type Follow = typeof follows.$inferSelect;
export type NewFollow = typeof follows.$inferInsert;

export type InboxRow = typeof inbox.$inferSelect;
export type NewInboxRow = typeof inbox.$inferInsert;

export type Task = typeof tasks.$inferSelect;
export type NewTask = typeof tasks.$inferInsert;

export type Change = typeof changes.$inferSelect;
export type NewChange = typeof changes.$inferInsert;

export type Thread = typeof threads.$inferSelect;
export type NewThread = typeof threads.$inferInsert;

export type Message = typeof messages.$inferSelect;
export type NewMessage = typeof messages.$inferInsert;

export type DocumentRow = typeof documents.$inferSelect;

export type PluginRow = typeof plugins.$inferSelect;
