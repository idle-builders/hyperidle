// search_plugins / edit_plugin platform actions. Action/ActionContext are local structural mirrors — nested Services cannot import the layer's own package.
// @lore: doc reads/writes through injected runners only — never repository directly; edit_document owns its own tx — no nested tx here

import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { type HyperIdleDb, type NewUser, plugins, type WriteExecutor } from "@hyperidle/db";
import {
	type ActionDeclaration,
	type ActionResult,
	type AvailablePluginView,
	type PluginScope as DeclaredPluginScope,
	type DocumentParentKind,
	type DocumentRow,
	type DocumentSlot,
	type DocumentView,
	type EditDocumentInput,
	type EditPluginInput,
	type EditPluginSource,
	editPlugin as editPluginDeclaration,
	editPluginInvariants,
	type PluginAddView,
	type PluginContributionView,
	type PluginListing,
	type PluginView,
	type Problem,
	type ScopeKind,
	type SearchDocumentsInput,
	type SearchPluginsInput,
	type StoredPluginContributionKind,
	searchPlugins as searchPluginsDeclaration,
} from "@hyperidle/domain-model";
import type { EventBus } from "@hyperidle/event-bus";
import { eq } from "drizzle-orm";
import { findBundledPlugin, listBundledPlugins } from "./bundled-plugins.js";
import type { PluginContribution } from "./plugin-contributions.js";
import {
	clearDetached,
	contributedEntityIds,
	forgetContributionsExcept,
	listContributions,
	recordContribution,
} from "./plugin-contributions.js";
import {
	agentItemId,
	disablePlugin,
	enablePlugin,
	getInstalledPlugin,
	getPluginEvenRemoved,
	type InstalledPlugin,
	type PluginScope as InstallerPluginScope,
	installPlugin,
	listInstalledPlugins,
	type PluginSource,
	removePlugin,
	skillItemId,
	workflowItemId,
} from "./plugin-installer.js";
import { type PluginManifest, parseMcpJson, parsePluginManifest } from "./plugin-manifest.js";

/**
 * Local structural mirror of `layers/core-api/src/actions/action.ts`'s
 * `ActionContext`/`Action` — same idiom `@hyperidle/document`'s
 * `action-types.ts` uses and explains at length.
 */
export interface ActionContext {
	readonly actor: string;
	readonly db: HyperIdleDb;
	readonly eventBus: EventBus;
	readonly now: string;
	readonly caller?: {
		readonly sessionId: string;
		readonly taskId: string | null;
		readonly threadId: string | null;
	};
	readonly internal?: boolean;
}

export interface Action<I = unknown, O = unknown> {
	readonly declaration: ActionDeclaration<I, O>;
	readonly run: (ctx: ActionContext, input: I) => Promise<ActionResult<O>>;
}

/** `search_documents`'s bound `run`, injected. */
type SearchDocumentsRunFn = (
	ctx: ActionContext,
	input: SearchDocumentsInput,
) => Promise<ActionResult<readonly DocumentRow[]>>;

/** `edit_document`'s bound `run`, injected the same way. */
type EditDocumentRunFn = (
	ctx: ActionContext,
	input: EditDocumentInput,
) => Promise<ActionResult<DocumentView>>;

/**
 * A plugin's own workflow trigger, as `edit_plugin` writes it: exactly
 * one of `event`/`schedule`.
 */
export interface NewPlatformWorkflow {
	readonly id: string;
	readonly teamId: string;
	readonly name: string;
	readonly agentId: string;
	readonly event: string | null;
	readonly schedule: string | null;
	/** Serialized JSON filter string; null means no filter. */
	readonly filter: string | null;
	readonly createdAt: string;
}

/**
 * The platform module's outward-facing deps. Everything
 * outside `@hyperidle/settings`'s own three tables arrives here: an agent is
 * a `users` row, a workflow is a `workflows` row, a document
 * write/read goes through the composed `edit_document`/`search_documents`
 * runners — this package may import neither `@hyperidle/user` nor the
 * layer's own document composition, so the layer's `compose.ts` binds each
 * to the real function.
 */
export interface PlatformActionsDeps {
	readonly agents: {
		insertIfAbsent(exec: WriteExecutor, values: NewUser, teamId: string | null): Promise<void>;
		setStatus(
			exec: WriteExecutor,
			ids: readonly string[],
			status: "active" | "inactive",
		): Promise<void>;
		list(
			exec: WriteExecutor,
			ids: readonly string[],
		): Promise<readonly { readonly id: string; readonly name: string }[]>;
		/** Put the plugin's version of an agent back: the fields its manifest declares. */
		restore(
			exec: WriteExecutor,
			id: string,
			values: {
				readonly name: string;
				readonly discipline: string;
				readonly what: string | null;
			},
		): Promise<void>;
	};
	readonly workflows: {
		insert(
			exec: WriteExecutor,
			values: NewPlatformWorkflow,
			opts?: { readonly onConflictDoNothing?: boolean },
		): Promise<void>;
		setLive(exec: WriteExecutor, ids: readonly string[], live: boolean): Promise<void>;
		remove(exec: WriteExecutor, ids: readonly string[]): Promise<void>;
		get(
			exec: WriteExecutor,
			id: string,
		): Promise<
			| (Pick<NewPlatformWorkflow, "event" | "schedule" | "filter"> & {
					readonly label: string;
					readonly userId: string;
			  })
			| undefined
		>;
		/** Put the plugin's routine back, live or paused as the plugin now is. */
		restore(
			exec: WriteExecutor,
			id: string,
			values: {
				readonly agentId: string;
				readonly event: string | null;
				readonly schedule: string | null;
				readonly filter: string | null;
				readonly paused: boolean;
			},
		): Promise<void>;
	};
	readonly editDocument: EditDocumentRunFn;
	readonly searchDocuments: SearchDocumentsRunFn;
	/** Base directory plugin files persist to. Absent → no on-disk
	 * install (no MCP servers reach a session; restore answers
	 * `no_install_path` for anything that needs a source file). */
	readonly pluginsBaseDir?: string;
	/** The plugins that ship inside the app, one folder each. Never `pluginsBaseDir`
	 * (install removes its destination first). Absent → no available rows. */
	readonly bundledPluginsDir?: string;
	readonly sharedServer?: boolean;
	/** Every team the viewer is in. */
	readonly viewerTeamIds: (db: HyperIdleDb, actorId: string) => Promise<readonly string[]>;
	/** Whether a team exists, asked of the module that owns teams. */
	readonly teams: {
		exists(exec: WriteExecutor, teamId: string): Promise<boolean>;
	};
}

// ---------------------------------------------------------------------------
// Row -> wire mapping.
// ---------------------------------------------------------------------------

function toDeclaredScope(scope: InstallerPluginScope): DeclaredPluginScope {
	return { kind: "team", teamId: scope.teamId };
}

/** `listInstalledPlugins`/`getInstalledPlugin` already exclude `state:
 * "removed"` — this is the defensive backstop matching `document-actions.ts`'s
 * own "transaction committed without writing a row" idiom: a real divergence
 * fails loudly here, never silently miscasts. */
function toListState(state: InstalledPlugin["state"]): "enabled" | "disabled" {
	if (state === "removed") {
		throw new Error("platform-actions: a removed plugin must never reach the view");
	}
	return state;
}

function toPluginView(
	p: InstalledPlugin,
	contributions: readonly PluginContributionView[],
): PluginView {
	return {
		id: p.id,
		name: p.name,
		version: p.version,
		description: p.description,
		state: toListState(p.state),
		scope: toDeclaredScope(p.scope),
		source: {
			...p.source,
			found:
				p.source.kind === "folder" || p.source.kind === "zip" ? existsSync(p.source.address) : true,
		},
		installedBy: p.installedBy,
		installedAt: p.installedAt,
		updatedAt: p.updatedAt,
		disabledAt: p.disabledAt,
		contributions: [...contributions],
	};
}

function internalCtx(ctx: ActionContext, now?: string): ActionContext {
	return { ...ctx, now: now ?? ctx.now, internal: true };
}

function problem(code: string, message: string, path?: string): { ok: false; problems: Problem[] } {
	return { ok: false, problems: [{ code, message, ...(path ? { path } : {}) }] };
}

// ---------------------------------------------------------------------------
// One document a plugin contributes — a skill, an agent's identity, or a
// workflow's prompt — before it is written.
// ---------------------------------------------------------------------------

interface ContributedDocumentSpec {
	readonly id: string;
	readonly title: string;
	readonly body: string;
	readonly slot: DocumentSlot;
	readonly parentKind: DocumentParentKind | null;
	readonly parentId: string | null;
	readonly scopeKind: ScopeKind;
	readonly scopeId: string;
	/** Craft this document belongs to; clusters context for agents of that discipline only. */
	readonly discipline?: string | null;
}

// Make a plugin's agent/workflow contributions live or not. Document half is separate (editDocument has its own transaction).
async function setNonDocumentContributionsLive(
	deps: PlatformActionsDeps,
	exec: WriteExecutor,
	ids: { readonly agentIds: readonly string[]; readonly workflowIds: readonly string[] },
	live: boolean,
): Promise<void> {
	await deps.agents.setStatus(exec, ids.agentIds, live ? "active" : "inactive");
	await deps.workflows.setLive(exec, ids.workflowIds, live);
}

/**
 * The document half of "make it live, or not" — an archive loop of
 * `edit_document({id, status})`, one edit and one `changes` row per
 * document, each attributed to the requesting person.
 */
async function setContributedDocumentsLive(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	documentIds: readonly string[],
	live: boolean,
): Promise<void> {
	if (documentIds.length === 0) return;
	const found = await deps.searchDocuments(ctx, { ids: [...documentIds] });
	const visibleIds = new Set((found.ok ? found.data : []).map((d) => d.id));
	for (const id of documentIds) {
		if (!visibleIds.has(id)) continue;
		const result = await deps.editDocument(ctx, { id, status: live ? "active" : "archived" });
		if (!result.ok) {
			throw new Error(
				`plugin document ${live ? "activate" : "archive"} failed for "${id}": ` +
					result.problems.map((p) => p.code).join(", "),
			);
		}
	}
}

async function runEditOrThrow(
	ctx: ActionContext,
	editDocument: EditDocumentRunFn,
	input: EditDocumentInput,
): Promise<void> {
	const result = await editDocument(ctx, input);
	if (!result.ok) {
		throw new Error(
			`plugin document upsert failed for "${input.id}": ` +
				result.problems.map((p) => p.code).join(", "),
		);
	}
}

/**
 * The read-then-edit upsert: `search_documents` finds which of these ids
 * already exist, then `edit_document` writes each — a fresh id gets its
 * title/body/slot/parent (create-only fields); an existing id gets only
 * `scopeKind`/`scopeId`/`status` refreshed. Neither `title` nor `body` is
 * ever in the update set — a reinstall over a person-edited body leaves it
 * alone.
 */
async function upsertContributedDocuments(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	specs: readonly ContributedDocumentSpec[],
): Promise<void> {
	if (specs.length === 0) return;
	const found = await deps.searchDocuments(ctx, { ids: specs.map((s) => s.id) });
	const existing = new Map((found.ok ? found.data : []).map((d) => [d.id, d]));

	for (const spec of specs) {
		const prev = existing.get(spec.id);
		if (!prev) {
			await runEditOrThrow(ctx, deps.editDocument, {
				id: spec.id,
				status: "active",
				scopeKind: spec.scopeKind,
				scopeId: spec.scopeId,
				title: spec.title,
				body: spec.body,
				slot: spec.slot,
				parent: spec.parentKind ? { kind: spec.parentKind, id: spec.parentId as string } : null,
				...(spec.discipline != null ? { discipline: spec.discipline } : {}),
			});
			continue;
		}

		if (prev.status === "archived") {
			await runEditOrThrow(ctx, deps.editDocument, { id: spec.id, status: "active" });
		}
		const scopeChanged = prev.scopeKind !== spec.scopeKind || prev.scopeId !== spec.scopeId;
		if (scopeChanged) {
			await runEditOrThrow(ctx, deps.editDocument, {
				id: spec.id,
				scopeKind: spec.scopeKind,
				scopeId: spec.scopeId,
			});
		} else if (prev.status !== "active" && prev.status !== "archived") {
			await runEditOrThrow(ctx, deps.editDocument, { id: spec.id, status: "active" });
		}
	}
}

/** What a contributed row is called, its slot when a document, and which of the plugin's agents it belongs to. */
interface ContributionFacts {
	readonly label: string;
	readonly slot: DocumentSlot | null;
	readonly agentId: string | null;
}

/** Each contributed row's facts, asked of the service that owns it. */
async function describeContributions(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	contributions: readonly PluginContribution[],
): Promise<ReadonlyMap<string, ContributionFacts>> {
	const idsOf = (kind: StoredPluginContributionKind): string[] =>
		contributions.filter((c) => c.kind === kind).map((c) => c.entityId);

	const agentIds = idsOf("agent");
	const workflowIds = idsOf("workflow");
	const documentIds = idsOf("document");

	const [agents, workflowRows, documentsResult] = await Promise.all([
		agentIds.length > 0 ? deps.agents.list(ctx.db, agentIds) : Promise.resolve([]),
		Promise.all(workflowIds.map((id) => deps.workflows.get(ctx.db, id))),
		documentIds.length > 0
			? deps.searchDocuments(ctx, { ids: documentIds })
			: Promise.resolve({ ok: true as const, data: [] as readonly DocumentRow[] }),
	]);

	const facts = new Map<string, ContributionFacts>();
	for (const a of agents) facts.set(a.id, { label: a.name, slot: null, agentId: null });
	const agentOfWorkflow = new Map<string, string>();
	workflowIds.forEach((id, i) => {
		const r = workflowRows[i];
		if (!r) return;
		agentOfWorkflow.set(id, r.userId);
		facts.set(id, { label: r.label, slot: null, agentId: r.userId });
	});
	if (documentsResult.ok) {
		for (const d of documentsResult.data) {
			const agentId =
				d.parentKind === "agent"
					? d.parentId
					: d.parentKind === "workflow" && d.parentId
						? (agentOfWorkflow.get(d.parentId) ?? null)
						: null;
			facts.set(d.id, { label: d.title, slot: d.slot, agentId });
			// A workflow's prompt is called what its document is called; its trigger is only the fallback.
			const reason = d.parentKind === "workflow" && d.parentId ? facts.get(d.parentId) : null;
			if (reason && d.parentId) facts.set(d.parentId, { ...reason, label: d.title });
		}
	}
	return facts;
}

/**
 * The plugin's own version of a contributed document, read off disk. Every
 * contributed document kind (skill, agent identity, workflow prompt) needs
 * its own branch here.
 */
function readPluginDocumentSource(
	installPath: string,
	pluginName: string,
	documentId: string,
	scopeKind: string,
	scopeId: string,
): string | null {
	const parsed = parsePluginManifest(installPath);
	if (parsed.ok) {
		for (const skill of parsed.manifest.skills) {
			if (skillItemId(pluginName, skill.dirName, scopeKind, scopeId) === documentId)
				return skill.body;
		}
		for (const agent of parsed.manifest.agents) {
			if (agent.identity === null) continue;
			const agentDbId = agentItemId(pluginName, agent.id, scopeKind, scopeId);
			if (`ki_af_${agentDbId}` === documentId) return agent.identity;
		}
		for (const workflow of parsed.manifest.workflows) {
			const workflowDbId = workflowItemId(pluginName, workflow.id, scopeKind, scopeId);
			if (`ki_rp_${workflowDbId}` === documentId) return workflow.prompt ?? null;
		}
	}
	return null;
}

/**
 * Put the plugin's version of one agent or reason back, read from the install's manifest: an
 * agent's name, discipline and what it does; a reason's trigger, paused only while the plugin is
 * off. False when the manifest no longer declares it.
 */
async function restoreAgentOrReason(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	plugin: InstalledPlugin,
	installPath: string,
	kind: "agent" | "workflow",
	entityId: string,
): Promise<boolean> {
	const parsed = parsePluginManifest(installPath);
	if (!parsed.ok) return false;
	const { kind: scopeKind, teamId: scopeId } = plugin.scope;
	if (kind === "agent") {
		const agent = parsed.manifest.agents.find(
			(a) => agentItemId(plugin.name, a.id, scopeKind, scopeId) === entityId,
		);
		if (!agent) return false;
		await deps.agents.restore(ctx.db, entityId, {
			name: agent.name,
			discipline: agent.discipline,
			what: agent.what,
		});
		return true;
	}
	const workflow = parsed.manifest.workflows.find(
		(r) => workflowItemId(plugin.name, r.id, scopeKind, scopeId) === entityId,
	);
	if (!workflow) return false;
	if (!(await deps.workflows.get(ctx.db, entityId))) return false;
	await ctx.db.transaction(async (tx) => {
		await deps.workflows.restore(tx, entityId, {
			agentId: agentItemId(plugin.name, workflow.agentId, scopeKind, scopeId),
			event: workflow.event,
			schedule: workflow.schedule,
			filter: workflow.filter,
			paused: plugin.state !== "enabled",
		});
	});
	return true;
}

// ---------------------------------------------------------------------------
// The contributions view — the MCP servers in the install's `mcp.json`, then
// the registry's rows (agents, workflows, documents).
// ---------------------------------------------------------------------------

async function pluginContributionsView(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	plugin: InstalledPlugin,
): Promise<PluginContributionView[]> {
	const view: PluginContributionView[] = [];
	for (const server of plugin.installPath ? parseMcpJson(plugin.installPath) : []) {
		const key = `${plugin.name}/${server.name}`;
		view.push({
			kind: "mcp_server",
			entityId: key,
			label: server.name,
			key,
			manifestKey: server.name,
			slot: null,
			agentId: null,
			detachedAt: null,
			detachedBy: null,
		});
	}

	const contributions = await listContributions(ctx.db, plugin.id);
	if (contributions.length > 0) {
		const facts = await describeContributions(ctx, deps, contributions);
		for (const c of contributions) {
			const f = facts.get(c.entityId);
			view.push({
				kind: c.kind,
				entityId: c.entityId,
				label: f?.label ?? c.entityId,
				key: c.entityId,
				manifestKey: c.entityId,
				slot: f?.slot ?? null,
				agentId: f?.agentId ?? null,
				detachedAt: c.detachedAt,
				detachedBy: c.detachedBy,
			});
		}
	}
	return view;
}

async function assemblePluginView(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	pluginId: string,
): Promise<PluginView> {
	const p = await getInstalledPlugin(ctx.db, pluginId);
	if (!p) {
		throw new Error(
			`platform-actions: expected plugin "${pluginId}" to exist after a successful write`,
		);
	}
	return toPluginView(p, await pluginContributionsView(ctx, deps, p));
}

// ---------------------------------------------------------------------------
// lookupPlugin — the not-found ladder every state/remove/restore change
// needs: a genuinely absent id is `unknown_plugin`;
// a plugin that WAS installed and is now `state: "removed"` is `plugin_removed`
// — a clearer answer than folding both into one generic 404.
// ---------------------------------------------------------------------------

type LookupResult =
	| { readonly ok: true; readonly plugin: InstalledPlugin }
	| { readonly ok: false; readonly problems: Problem[] };

async function lookupPlugin(
	ctx: ActionContext,
	id: string,
	opts: { readonly evenRemoved?: boolean } = {},
): Promise<LookupResult> {
	const existing = opts.evenRemoved
		? await getPluginEvenRemoved(ctx.db, id)
		: await getInstalledPlugin(ctx.db, id);
	if (existing) return { ok: true, plugin: existing };

	const [row] = await ctx.db
		.select({ state: plugins.state })
		.from(plugins)
		.where(eq(plugins.id, id))
		.limit(1);
	if (row?.state === "removed") {
		return problem("plugin_removed", `Plugin "${id}" was removed.`, "id");
	}
	return problem("unknown_plugin", `Plugin "${id}" not found.`, "id");
}

// ---------------------------------------------------------------------------
// edit_plugin's four change branches.
// ---------------------------------------------------------------------------

/** Where to fetch from. A bundled name resolves only against the server's own
 * listing (`bundled-plugins.ts`); no match is `null`, never a path. */
function toPluginSource(source: EditPluginSource, bundledPluginsDir?: string): PluginSource | null {
	switch (source.kind) {
		case "folder":
			return { kind: "folder", path: source.path };
		case "git":
			return { kind: "git", url: source.url };
		case "zip":
			return { kind: "zip", path: source.path };
		case "bundled": {
			const bundled = findBundledPlugin(bundledPluginsDir, source.name);
			return bundled ? { kind: "folder", path: bundled.path } : null;
		}
	}
}

async function installRun(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	source: EditPluginSource,
): Promise<ActionResult<PluginView>> {
	if (deps.sharedServer && source.kind !== "bundled") {
		return problem("install_failed", "On a shared server only bundled plugins can be installed.");
	}
	// @lore: install folder is <name>@<teamId>; a non-existent teamId could escape the install root via remove-and-copy, so refused before any write
	if (!(await deps.teams.exists(ctx.db, source.scope.teamId))) {
		return problem(
			"unknown_team",
			`No team "${source.scope.teamId}" to install the plugin for.`,
			"source.scope.teamId",
		);
	}
	const pluginSource = toPluginSource(source, deps.bundledPluginsDir);
	if (!pluginSource) {
		return problem(
			"install_failed",
			`No bundled plugin named "${source.kind === "bundled" ? source.name : ""}".`,
		);
	}
	const result = await installPlugin(ctx.db, {
		source: pluginSource,
		...(source.kind === "bundled"
			? { recordedSource: { kind: "bundled", address: source.name } as const }
			: {}),
		installedBy: ctx.actor,
		scope: source.scope,
		now: ctx.now,
		...(deps.pluginsBaseDir ? { pluginsBaseDir: deps.pluginsBaseDir } : {}),
	});
	if (!result.ok) return problem("install_failed", result.reason);

	const { plugin, skills, agents, workflows, scopeKind, scopeId, installTs } = result;

	const agentIds: string[] = [];
	const workflowIds: string[] = [];
	const documentSpecs: ContributedDocumentSpec[] = [];

	for (const skill of skills) {
		documentSpecs.push({
			id: skillItemId(plugin.name, skill.dirName, scopeKind, scopeId),
			title: skill.dirName,
			body: skill.body,
			slot: "skill",
			parentKind: null,
			parentId: null,
			scopeKind: scopeKind as ScopeKind,
			scopeId,
			discipline: skill.discipline ?? null,
		});
	}

	for (const agentSpec of agents) {
		const dbId = agentItemId(plugin.name, agentSpec.id, scopeKind, scopeId);
		agentIds.push(dbId);
		if (agentSpec.identity) {
			documentSpecs.push({
				id: `ki_af_${dbId}`,
				title: `${agentSpec.name} — identity`,
				body: agentSpec.identity,
				slot: "agent_file",
				parentKind: "agent",
				parentId: dbId,
				scopeKind: "user",
				scopeId: dbId,
			});
		}
	}

	for (const workflowSpec of workflows) {
		const workflowDbId = workflowItemId(plugin.name, workflowSpec.id, scopeKind, scopeId);
		workflowIds.push(workflowDbId);
		if (workflowSpec.prompt) {
			documentSpecs.push({
				id: `ki_rp_${workflowDbId}`,
				title: workflowSpec.name || "Workflow",
				body: workflowSpec.prompt,
				slot: "prompt",
				parentKind: "workflow",
				parentId: workflowDbId,
				scopeKind: scopeKind as ScopeKind,
				scopeId,
			});
		}
	}

	// A workflow nobody has edited takes the plugin's trigger again on reinstall; an edited one keeps its own.
	const editedWorkflows = new Set(
		(await listContributions(ctx.db, plugin.id))
			.filter((c) => c.kind === "workflow" && c.detachedAt !== null)
			.map((c) => c.entityId),
	);

	// Phase 1 — agents and workflows materialize, in ONE transaction.
	await ctx.db.transaction(async (tx) => {
		for (const agentSpec of agents) {
			const dbId = agentItemId(plugin.name, agentSpec.id, scopeKind, scopeId);
			await deps.agents.insertIfAbsent(
				tx,
				{
					id: dbId,
					kind: "ai",
					name: agentSpec.name,
					// A plugin agent spec declares a discipline, never a role —
					// `role` is RBAC only (founder | member | agent | system).
					role: "agent",
					discipline: agentSpec.discipline,
					what: agentSpec.what,
					status: "active",
					agentCategory: agentSpec.agentCategory,
					createdAt: installTs,
				},
				scopeId,
			);
		}

		for (const workflowSpec of workflows) {
			const workflowDbId = workflowItemId(plugin.name, workflowSpec.id, scopeKind, scopeId);
			const agentDbId = agentItemId(plugin.name, workflowSpec.agentId, scopeKind, scopeId);
			const existing = await deps.workflows.get(tx, workflowDbId);
			if (existing) {
				if (
					!editedWorkflows.has(workflowDbId) &&
					(existing.userId !== agentDbId ||
						existing.event !== workflowSpec.event ||
						existing.schedule !== workflowSpec.schedule ||
						existing.filter !== workflowSpec.filter)
				) {
					await deps.workflows.restore(tx, workflowDbId, {
						agentId: agentDbId,
						event: workflowSpec.event,
						schedule: workflowSpec.schedule,
						filter: workflowSpec.filter,
						paused: false,
					});
				}
				continue;
			}
			await deps.workflows.insert(
				tx,
				{
					id: workflowDbId,
					teamId: scopeId,
					name: workflowSpec.name,
					agentId: agentDbId,
					event: workflowSpec.event,
					schedule: workflowSpec.schedule,
					filter: workflowSpec.filter,
					createdAt: installTs,
				},
				{ onConflictDoNothing: true },
			);
		}

		await setNonDocumentContributionsLive(
			deps,
			tx,
			{ agentIds, workflowIds: workflowIds.filter((id) => !editedWorkflows.has(id)) },
			true,
		);
	});

	// Phase 2 — after that transaction commits: the plugin's documents,
	// through `editDocument`'s read-then-edit upsert. BEFORE the
	// contribution registry records these ids (Phase 3).
	const installCtx = internalCtx(ctx, installTs);
	await upsertContributedDocuments(installCtx, deps, documentSpecs);

	// Phase 3 — the contribution registry.
	let staleDocumentIds: readonly string[] = [];
	const documentIds = documentSpecs.map((d) => d.id);
	await ctx.db.transaction(async (tx) => {
		for (const [kind, ids] of [
			["agent", agentIds],
			["workflow", workflowIds],
			["document", documentIds],
		] as const) {
			for (const entityId of ids) {
				await recordContribution(tx, { pluginId: plugin.id, kind, entityId, ts: installTs });
			}
			const stale = await forgetContributionsExcept(tx, {
				pluginId: plugin.id,
				kind,
				keepEntityIds: ids,
			});
			if (kind === "document") staleDocumentIds = stale;
			if (kind === "workflow") await deps.workflows.remove(tx, stale);
			if (kind === "agent") await deps.agents.setStatus(tx, stale, "inactive");
		}
	});

	// Phase 4 — the document half of "forget what's stale".
	if (staleDocumentIds.length > 0) {
		await setContributedDocumentsLive(installCtx, deps, staleDocumentIds, false);
	}

	return { ok: true, data: await assemblePluginView(ctx, deps, plugin.id) };
}

async function stateRun(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	id: string,
	state: "enabled" | "disabled",
): Promise<ActionResult<PluginView>> {
	// A removed plugin's rows are only paused, so switching it back on undoes the remove.
	const found = await lookupPlugin(ctx, id, { evenRemoved: true });
	if (!found.ok) return found;

	if (state === "enabled") await enablePlugin(ctx.db, id, ctx.now);
	else await disablePlugin(ctx.db, id, ctx.now);

	const [agentIds, workflowIds, documentIds] = await Promise.all([
		contributedEntityIds(ctx.db, id, "agent"),
		contributedEntityIds(ctx.db, id, "workflow"),
		contributedEntityIds(ctx.db, id, "document"),
	]);
	const live = state === "enabled";
	await ctx.db.transaction(async (tx) => {
		await setNonDocumentContributionsLive(deps, tx, { agentIds, workflowIds }, live);
	});
	await setContributedDocumentsLive(internalCtx(ctx), deps, documentIds, live);

	return { ok: true, data: await assemblePluginView(ctx, deps, id) };
}

async function removeRun(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	id: string,
): Promise<ActionResult<PluginView>> {
	const found = await lookupPlugin(ctx, id);
	if (!found.ok) return found;

	// The pre-remove state — `state: "removed"` is not a member of
	// `PluginListState`, so there is no valid view to build AFTER removing;
	// the answer is the row as it stood the moment asked.
	const preView = await assemblePluginView(ctx, deps, id);

	await removePlugin(ctx.db, id, ctx.now);

	const [agentIds, workflowIds, documentIds] = await Promise.all([
		contributedEntityIds(ctx.db, id, "agent"),
		contributedEntityIds(ctx.db, id, "workflow"),
		contributedEntityIds(ctx.db, id, "document"),
	]);
	await ctx.db.transaction(async (tx) => {
		await setNonDocumentContributionsLive(deps, tx, { agentIds, workflowIds }, false);
	});
	await setContributedDocumentsLive(internalCtx(ctx), deps, documentIds, false);

	return { ok: true, data: preView };
}

async function restoreRun(
	ctx: ActionContext,
	deps: PlatformActionsDeps,
	id: string,
	contributionKey: string,
): Promise<ActionResult<PluginView>> {
	const found = await lookupPlugin(ctx, id);
	if (!found.ok) return found;
	const existing = found.plugin;

	const owned = await listContributions(ctx.db, id);
	const registryMatch = owned.find((c) => c.entityId === contributionKey);
	if (!registryMatch) {
		return problem(
			"unknown_contribution",
			`Plugin "${id}" did not contribute "${contributionKey}".`,
		);
	}
	if (!existing.installPath) {
		return problem(
			"no_install_path",
			"This plugin has no recorded install path — it was installed before restore was " +
				"supported, or on a server not configured with a plugins directory. Reinstall the " +
				"plugin to enable restore.",
		);
	}
	if (registryMatch.kind !== "document") {
		const restored = await restoreAgentOrReason(
			ctx,
			deps,
			existing,
			existing.installPath,
			registryMatch.kind,
			contributionKey,
		);
		if (!restored) {
			return problem(
				"source_not_found",
				`The plugin no longer declares "${contributionKey}" under ${existing.installPath}.`,
			);
		}
		await clearDetached(ctx.db, { kind: registryMatch.kind, entityId: contributionKey });
		return { ok: true, data: await assemblePluginView(ctx, deps, id) };
	}
	const sourceBody = readPluginDocumentSource(
		existing.installPath,
		existing.name,
		contributionKey,
		existing.scope.kind,
		existing.scope.teamId,
	);
	if (sourceBody === null) {
		return problem(
			"source_not_found",
			`Source for "${contributionKey}" not found under ${existing.installPath}. The plugin ` +
				"install may be corrupted.",
		);
	}
	const editResult = await deps.editDocument(internalCtx(ctx), {
		id: contributionKey,
		body: sourceBody,
	});
	if (!editResult.ok) {
		return problem("restore_failed", editResult.problems.map((p) => p.message).join("; "));
	}
	await clearDetached(ctx.db, { kind: "document", entityId: contributionKey });
	return { ok: true, data: await assemblePluginView(ctx, deps, id) };
}

// ---------------------------------------------------------------------------
// search_plugins — every install, then the bundled plugins this viewer's
// team (or, for a factory plugin, nobody) has not installed.
// ---------------------------------------------------------------------------

function matchesSearchFilter(
	p: { readonly id: string; readonly name: string; readonly state: string },
	input: SearchPluginsInput,
): boolean {
	if (input.ids && !input.ids.includes(p.id)) return false;
	if (input.state && p.state !== input.state) return false;
	if (input.text) {
		const needle = input.text.toLowerCase();
		if (!(p.id.toLowerCase().includes(needle) || p.name.toLowerCase().includes(needle)))
			return false;
	}
	return true;
}

/** What a plugin in `path` would add, kind by kind, each with the name of the agent it belongs to. */
function manifestAdds(manifest: PluginManifest, path: string): PluginAddView[] {
	const nameOf = new Map(manifest.agents.map((a) => [a.id, a.name]));
	const add = (
		kind: PluginAddView["kind"],
		label: string,
		extra: Partial<Pick<PluginAddView, "slot" | "agent" | "what">> = {},
	): PluginAddView => ({ kind, label, slot: null, agent: null, what: null, ...extra });
	return [
		...manifest.agents.flatMap((a) => [
			add("agent", a.name, { what: a.what }),
			...(a.identity === null
				? []
				: [add("document", `${a.name} — identity`, { slot: "agent_file", agent: a.name })]),
		]),
		...manifest.skills.map((k) => add("document", k.dirName, { slot: "skill" })),
		...manifest.workflows.flatMap((r) => {
			const agent = nameOf.get(r.agentId) ?? null;
			return [
				add("workflow", r.name, { agent }),
				...(r.prompt ? [add("document", r.name, { slot: "prompt", agent })] : []),
			];
		}),
		...parseMcpJson(path).map((m) => add("mcp_server", m.name)),
	];
}

/**
 * The bundled plugins still to install for this viewer. A factory install
 * covers everyone; a team plugin is covered only once every team the viewer is
 * in has it, so another team's install leaves it available here. A viewer
 * in no team can only install factory-wide, so only factory plugins are
 * offered to them. A removed install is a tombstone
 * `listInstalledPlugins` never returns — the plugin is available again.
 */
function availableBundledPlugins(
	bundledPluginsDir: string | undefined,
	installed: readonly InstalledPlugin[],
	viewerTeamIds: readonly string[],
): AvailablePluginView[] {
	const installedFor = (name: string, teamId: string): boolean =>
		installed.some((p) => p.name === name && p.scope.teamId === teamId);
	const covered = (name: string): boolean =>
		viewerTeamIds.every((teamId) => installedFor(name, teamId));
	if (viewerTeamIds.length === 0) return [];
	return listBundledPlugins(bundledPluginsDir)
		.filter(({ manifest }) => !covered(manifest.name))
		.map(({ manifest, path }) => ({
			id: manifest.name,
			name: manifest.name,
			version: manifest.version,
			description: manifest.description,
			state: "available",
			adds: manifestAdds(manifest, path),
		}));
}

export function createPlatformActions(deps: PlatformActionsDeps): readonly Action[] {
	if (
		deps.bundledPluginsDir &&
		deps.pluginsBaseDir &&
		resolve(deps.bundledPluginsDir) === resolve(deps.pluginsBaseDir)
	) {
		throw new Error(
			"createPlatformActions: the bundled plugins directory cannot be where installs are copied to",
		);
	}

	async function searchPluginsRun(
		ctx: ActionContext,
		input: SearchPluginsInput,
	): Promise<ActionResult<PluginListing[]>> {
		const viewerTeamIds = await deps.viewerTeamIds(ctx.db, ctx.actor);
		const allInstalled = await listInstalledPlugins(ctx.db);
		const available = availableBundledPlugins(
			deps.bundledPluginsDir,
			allInstalled,
			viewerTeamIds,
		).filter((p) => matchesSearchFilter(p, input));
		const filtered = allInstalled.filter((p) => matchesSearchFilter(p, input));
		if (filtered.length === 0) return { ok: true, data: available };

		const data: PluginListing[] = [];
		for (const p of filtered) {
			data.push(toPluginView(p, await pluginContributionsView(ctx, deps, p)));
		}
		return { ok: true, data: [...data, ...available] };
	}

	function editPluginRun(
		ctx: ActionContext,
		input: EditPluginInput,
	): Promise<ActionResult<PluginView>> {
		const pureProblems = editPluginInvariants(input);
		if (pureProblems.length > 0) return Promise.resolve({ ok: false, problems: pureProblems });

		if (input.source) return installRun(ctx, deps, input.source);

		// `editPluginInvariants`'s `plugin_id_required` already guarantees `id`
		// is present for every branch below.
		const id = input.id;
		if (id === undefined) {
			throw new Error("edit_plugin: editPluginInvariants guarantees id for state/remove/restore");
		}
		if (input.state !== undefined) return stateRun(ctx, deps, id, input.state);
		if (input.remove === true) return removeRun(ctx, deps, id);
		if (input.restore) return restoreRun(ctx, deps, id, input.restore.contribution);

		throw new Error(
			"edit_plugin: editPluginInvariants guarantees one of source/state/remove/restore",
		);
	}

	return [
		{ declaration: searchPluginsDeclaration, run: searchPluginsRun } as Action,
		{ declaration: editPluginDeclaration, run: editPluginRun } as Action,
	];
}
