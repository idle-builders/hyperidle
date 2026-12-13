import { randomUUID } from "node:crypto";
import type {
	DocumentRow as DbDocumentRow,
	NewChange,
	Team,
	User,
	WriteExecutor,
} from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import {
	canReadDocument,
	type DocumentAs,
	type DocumentParentKind,
	type DocumentSlot,
	type DocumentView,
	type DocumentRow as DomainDocumentRow,
	documentAs,
	type EditDocumentInput,
	editDocument as editDocumentDeclaration,
	editDocumentInvariants,
	type OpenDocumentInput,
	openDocument as openDocumentDeclaration,
	type Problem,
	type SearchDocumentsInput,
	scopeKindToLabel,
	searchDocuments as searchDocumentsDeclaration,
	searchDocumentsInvariants,
} from "@hyperidle/domain-model";
import { type ChangesRow, objectEvent } from "@hyperidle/event-bus";
import type { Action, ActionContext } from "./action-types.js";
import {
	assertParentInvariants,
	assertSlotFree,
	bumpRead,
	DocumentInvariantError,
	type DocumentSearchFilter,
	type DocumentSearchViewer,
	getDocument,
	insertDocument,
	listAncestors,
	listWiderDescendants,
	narrowDescendantScope,
	nextPositionForParent,
	searchDocumentRows,
	updateDocument,
} from "./document-store.js";
import { assembleSessionDocuments } from "./session-documents.js";

/**
 * The document module's outward-facing deps. `changes`
 * and `onBodyChanged` are written to only by `edit_document`; `openParent` is
 * read by `edit_document` for a `task`/`thread` parent's existence and team.
 */
export interface DocumentActionsDeps {
	readonly changes: {
		appendChange(exec: WriteExecutor, row: NewChange): Promise<unknown>;
	};
	readonly users: {
		getUserById(
			exec: WriteExecutor,
			id: string,
		): Promise<(User & { readonly teamIds: readonly string[] }) | undefined>;
		/** agents owned by this person. */
		listOwnedBy(exec: WriteExecutor, ownerId: string): Promise<readonly User[]>;
	};
	readonly org: { getTeam(exec: WriteExecutor, q: { id: string }): Promise<Team | undefined> };
	/**
	 * Existence of a `task`/`thread` parent, asked of the module that owns it,
	 * plus that parent's team — the task-team fallback needs both, and one
	 * crossing is cheaper than two.
	 */
	readonly openParent: (
		ctx: ActionContext,
		kind: "task" | "thread",
		id: string,
	) => Promise<{ readonly exists: boolean; readonly teamId?: string }>;
	/**
	 * Existence of an `agent`/`subscription` parent — asked only on the
	 * internal path (`ctx.internal`), since a client-named one is refused
	 * before this is ever reached (`forbidden_parent_kind`). Bound in
	 * `compose.ts` to the users/subscription reads already injected
	 * elsewhere: an agent is a `users` row, a subscription is
	 * `@hyperidle/user`'s `getSubscription` — the user module owns
	 * `subscriptions` too.
	 */
	readonly systemParentExists: (
		exec: WriteExecutor,
		kind: "agent" | "subscription",
		id: string,
	) => Promise<boolean>;
	/**
	 * Bound in `compose.ts` to `markDetached`, called inside the
	 * edit's transaction when `body` changed, with who changed it.
	 */
	readonly onBodyChanged: (exec: WriteExecutor, documentId: string, actor: string) => Promise<void>;
	/** Who follows the document — the user module owns subscriptions. */
	readonly followersOf: (exec: WriteExecutor, documentId: string) => Promise<readonly string[]>;
	readonly wsPush?: (topic: string, envelope: unknown) => void;
}

const logger = createLogger({ pkg: "document.document-actions" });

// ---------------------------------------------------------------------------
// Row -> domain mapping. The store's row has no `as` column (derived, never stored); `documentAs` derives
// it back. The structural cast (like `task-actions.ts`'s `as unknown as DomainTask`) stands in for a
// sixteen-field manual copy.
// ---------------------------------------------------------------------------
function toDocumentRow(row: DbDocumentRow): DomainDocumentRow {
	return {
		...(row as unknown as Omit<DomainDocumentRow, "as">),
		as: documentAs(row),
	};
}

/**
 * Resolves `:subjects` once per call, exactly as `thread` already resolves
 * `listOwnedBy` (`thread-actions.ts:77`): the actor plus every agent that
 * actor owns. Team scope never limits who reads — everyone reads every team.
 */
async function resolveViewer(
	ctx: ActionContext,
	deps: DocumentActionsDeps,
): Promise<DocumentSearchViewer> {
	const owned = await deps.users.listOwnedBy(ctx.db, ctx.actor);
	return { subjects: [ctx.actor, ...owned.map((u) => u.id)] };
}

// Resolve a scope display name. Nested Service reaches users/org through injected deps, not direct imports.
export async function resolveScopeName(
	deps: Pick<DocumentActionsDeps, "users" | "org">,
	exec: WriteExecutor,
	scopeKind: string,
	scopeId: string | null,
): Promise<string> {
	// factory always resolves to "Factory" — NOT routed through
	// scopeKindToLabel (which would return "Shared"); a deliberate override.
	if (scopeKind === "factory") return "Factory";

	if (!scopeId) return scopeKindToLabel(scopeKind);

	if (scopeKind === "user") {
		const user = await deps.users.getUserById(exec, scopeId);
		return user?.name ?? scopeKindToLabel("user");
	}

	if (scopeKind === "team") {
		const team = await deps.org.getTeam(exec, { id: scopeId });
		return team?.name ?? scopeKindToLabel("team");
	}

	return scopeKindToLabel(scopeKind);
}

/** `SearchDocumentsInput` -> `DocumentSearchFilter`, dropping every `undefined`
 * field rather than passing it through — the store's own filter type has no
 * optional-vs-absent distinction to preserve. */
function toSearchFilter(input: SearchDocumentsInput): DocumentSearchFilter {
	return {
		...(input.ids !== undefined ? { ids: input.ids } : {}),
		...(input.text !== undefined ? { text: input.text } : {}),
		...(input.inTree !== undefined ? { inTree: input.inTree } : {}),
		...(input.parent !== undefined ? { parent: input.parent } : {}),
		...(input.slot !== undefined ? { slot: input.slot } : {}),
		...(input.status !== undefined ? { status: input.status } : {}),
		...(input.scopeKind !== undefined ? { scopeKind: input.scopeKind } : {}),
		...(input.discipline !== undefined ? { discipline: input.discipline } : {}),
		...(input.as !== undefined ? { as: input.as as DocumentAs } : {}),
		...(input.unusedSince !== undefined ? { unusedSince: input.unusedSince } : {}),
		...(input.sort !== undefined ? { sort: input.sort } : {}),
		...(input.limit !== undefined ? { limit: input.limit } : {}),
		...(input.offset !== undefined ? { offset: input.offset } : {}),
	};
}

/**
 * Same parent, `row` excluded, same order. A
 * non-root row (a real `parentKind`) reuses `search_documents`'s own
 * `parent` shape. A root row (`parentKind === null`) has no `parent` shape
 * to ask for — `search_documents`'s schema requires a `kind` — so this reads
 * the whole browsable tree (`inTree: true`, the same 200-row cap
 * `DocumentList.tsx` already accepts) and keeps only
 * the other roots, in the tree's own `position, title` order.
 */
async function siblingsOf(
	ctx: ActionContext,
	viewer: DocumentSearchViewer,
	row: DbDocumentRow,
): Promise<DbDocumentRow[]> {
	if (row.parentKind !== null && row.parentId !== null) {
		const rows = await searchDocumentRows(
			ctx.db,
			{ parent: { kind: row.parentKind as DocumentParentKind, id: row.parentId } },
			viewer,
		);
		return rows.filter((r) => r.id !== row.id);
	}
	const rows = await searchDocumentRows(ctx.db, { inTree: true }, viewer);
	return rows.filter((r) => r.parentKind === null && r.id !== row.id);
}

/**
 * `listAncestors` reads the true stored chain, unfiltered — it has to, the
 * store never sees a viewer. A cross-team (or otherwise unreadable) ancestor
 * must not leak its title/body into the breadcrumb, so the chain is walked
 * nearest-to-root and cut at the first ancestor the viewer cannot read: a
 * path with a hole (visible root, invisible parent, visible-again document)
 * would still be a lie about what stands between them, so nothing beyond the
 * cut is kept either, not just the unreadable row itself.
 */
function visibleAncestors(
	viewer: DocumentSearchViewer,
	ancestorRows: readonly DbDocumentRow[], // root-first, as `listAncestors` returns them
): DbDocumentRow[] {
	const nearestFirst = [...ancestorRows].reverse();
	const kept: DbDocumentRow[] = [];
	for (const ancestor of nearestFirst) {
		if (!canReadDocument(viewer.subjects, ancestor)) break;
		kept.push(ancestor);
	}
	return kept.reverse(); // back to root-first
}

/**
 * Strips a leading H1 heading from a markdown body when the heading text
 * matches the document title exactly (trimmed). Handles: leading blank lines,
 * CRLF, ATX headings (`# text` or `# text ##`), setext H1 (`text\n===`).
 * Returns body unchanged when the heading text differs.
 */
function stripLeadingTitleHeading(body: string, title: string): string {
	if (!title) return body;

	// Skip leading blank/whitespace-only lines to find the heading start.
	const blankPrefixMatch = /^(?:[ \t]*(?:\r\n|\r|\n))*/.exec(body);
	const rest = body.slice(blankPrefixMatch?.[0].length ?? 0);

	// ATX H1: `# heading text` with optional trailing ` #...`
	const atxMatch = /^#[ \t]+(.*?)(?:[ \t]+#+)?[ \t]*(?:\r\n|\r|\n|$)/.exec(rest);
	if (atxMatch) {
		if ((atxMatch[1] ?? "").trim() !== title.trim()) return body;
		return rest.slice(atxMatch[0].length).replace(/^(?:[ \t]*(?:\r\n|\r|\n))+/, "");
	}

	// Setext H1: non-blank text line followed by a `===...` underline.
	const setextMatch = /^([^\r\n]+?)[ \t]*(?:\r\n|\r|\n)[ \t]*=+[ \t]*(?:\r\n|\r|\n|$)/.exec(rest);
	if (setextMatch) {
		if ((setextMatch[1] ?? "").trim() !== title.trim()) return body;
		return rest.slice(setextMatch[0].length).replace(/^(?:[ \t]*(?:\r\n|\r|\n))+/, "");
	}

	return body;
}

/**
 * Builds the `DocumentView` for an already-loaded row. Counts nothing —
 * `open_document.run` is the visibility check plus this plus `bumpRead`;
 * `edit_document.run` calls this directly on the row it just wrote, so
 * an edit is never a read. Copying `edit_task`'s
 * `return openTaskRun(...)` here would be the bug this split avoids —
 * top-level and exported (not nested inside `createDocumentActions`) so it
 * is directly testable on its own, independent of the visibility door.
 */
export async function assembleDocumentView(
	ctx: ActionContext,
	deps: DocumentActionsDeps,
	row: DbDocumentRow,
): Promise<DocumentView> {
	const viewer = await resolveViewer(ctx, deps);
	const [ancestorRows, childRows, siblingRows, scopeName, followers] = await Promise.all([
		listAncestors(ctx.db, row.id),
		searchDocumentRows(ctx.db, { parent: { kind: "document", id: row.id } }, viewer),
		siblingsOf(ctx, viewer, row),
		resolveScopeName(deps, ctx.db, row.scopeKind, row.scopeId),
		deps.followersOf(ctx.db, row.id),
	]);
	return {
		document: toDocumentRow(row),
		ancestors: visibleAncestors(viewer, ancestorRows).map(toDocumentRow),
		children: childRows.map(toDocumentRow),
		siblings: siblingRows.map(toDocumentRow),
		scopeName,
		followers: new Set(followers.filter((id) => id !== ctx.actor)).size,
	};
}

/**
 * Thrown inside `edit_document`'s transaction to abort the write and surface
 * a `Problem` list — the same shape `thread-actions.ts`'s `VerdictRaceConflict`
 * uses. Throwing (rather than returning) inside `db.transaction` rolls the
 * write back, so "a refused edit writes nothing" holds even for the checks
 * that must run against live state inside the transaction (the cycle check
 * requires live state — two moves that look legal independently can together produce a cycle).
 */
class EditRefused extends Error {
	readonly problems: readonly Problem[];
	constructor(problems: readonly Problem[]) {
		super("edit refused");
		this.problems = problems;
	}
}

/**
 * A `changes` row `edit_document` wrote inside its own transaction, captured
 * for the post-commit push. `kind` here is the DB
 * vocabulary (`changes_kind_ck`); the wire `kind` is derived from it, never
 * the other way around (mirrors `thread-actions.ts`'s `PushableChange`).
 */
interface PushableChange {
	readonly id: string;
	readonly objectId: string;
	readonly kind: "created" | "changed";
	readonly actor: string;
	readonly before: Record<string, unknown> | null;
	readonly after: Record<string, unknown>;
	readonly at: string;
}

function wireKindFor(kind: PushableChange["kind"]): "document.created" | "document.changed" {
	return `document.${kind}` as "document.created" | "document.changed";
}

// Post-commit push on both document:<id> and the global `documents` topic (no field values — title is private).
// No-op when deps.wsPush is absent.
function pushChanges(deps: DocumentActionsDeps, rows: readonly PushableChange[]): void {
	if (!deps.wsPush) return;
	for (const row of rows) {
		const kind = wireKindFor(row.kind);
		const docTopic = `document:${row.objectId}`;
		deps.wsPush(docTopic, {
			type: "update",
			topic: docTopic,
			kind,
			data: {
				id: row.id,
				object: "document",
				objectId: row.objectId,
				kind,
				actor: row.actor,
				before: row.before,
				after: row.after,
				at: row.at,
			},
		});
		deps.wsPush("documents", {
			type: "update",
			topic: "documents",
			kind,
			data: {
				id: row.id,
				object: "document",
				objectId: row.objectId,
				kind,
				actor: row.actor,
				before: null,
				after: null,
				at: row.at,
			},
		});
	}
}

/**
 * Post-commit, once per `changes` row this call appended — the SAME rows
 * `pushChanges` pushes over the socket — the idiom
 * thread and document use for the socket. `objectEvent` wants the raw
 * `changes`-row shape (JSON text); re-encoding `PushableChange`'s already
 * decoded `before`/`after` here keeps one canonical builder shared by every
 * module instead of a second one over decoded values.
 */
function emitObjectEvents(
	eventBus: ActionContext["eventBus"],
	rows: readonly PushableChange[],
): void {
	for (const row of rows) {
		const changesRow: ChangesRow = {
			id: row.id,
			object: "document",
			objectId: row.objectId,
			kind: row.kind,
			actor: row.actor,
			before: row.before === null ? null : JSON.stringify(row.before),
			after: JSON.stringify(row.after),
			at: row.at,
		};
		eventBus.emit(objectEvent(changesRow));
	}
}

/** Only the fields that differ (plus `id`) — the `changes` row's diff shape.
 */
function diffFields(
	id: string,
	prev: DbDocumentRow | null,
	patch: Readonly<Record<string, unknown>>,
): { before: Record<string, unknown> | null; after: Record<string, unknown> } {
	if (prev === null) {
		return { before: null, after: { id, ...patch } };
	}
	const before: Record<string, unknown> = {};
	const after: Record<string, unknown> = {};
	for (const [key, value] of Object.entries(patch)) {
		const prevValue = (prev as unknown as Record<string, unknown>)[key];
		if (prevValue !== value) {
			before[key] = prevValue;
			after[key] = value;
		}
	}
	return { before: { id, ...before }, after: { id, ...after } };
}

/**
 * Default-scope derivation — the actor's team when they are in exactly one (an agent always
 * is) → calling task's team → factory. A person in several teams has no one team to default to.
 */
async function deriveDefaultScope(
	ctx: ActionContext,
	deps: DocumentActionsDeps,
): Promise<{ readonly scopeKind: string; readonly scopeId: string | null }> {
	const actorTeamIds = (await deps.users.getUserById(ctx.db, ctx.actor))?.teamIds ?? [];
	let teamId = actorTeamIds.length === 1 ? (actorTeamIds[0] ?? null) : null;
	if (!teamId && ctx.caller?.taskId) {
		const parent = await deps.openParent(ctx, "task", ctx.caller.taskId);
		teamId = parent.teamId ?? null;
	}
	return teamId ? { scopeKind: "team", scopeId: teamId } : { scopeKind: "factory", scopeId: null };
}

/**
 * Returns the calling task or thread as the artifact parent stamp — matches `send_message`'s
 * `review.taskId`. `null` only when the caller has neither, which `artifact_no_parent` already
 * refuses before this is ever called with no explicit parent.
 */
function stampedArtifactParent(
	ctx: ActionContext,
): { readonly kind: "task" | "thread"; readonly id: string } | null {
	if (ctx.caller?.taskId) return { kind: "task", id: ctx.caller.taskId };
	if (ctx.caller?.threadId) return { kind: "thread", id: ctx.caller.threadId };
	return null;
}

export function createDocumentActions(deps: DocumentActionsDeps): readonly Action[] {
	// -----------------------------------------------------------------------
	// search_documents
	// -----------------------------------------------------------------------
	async function searchDocumentsRun(
		ctx: ActionContext,
		input: SearchDocumentsInput,
	): Promise<
		{ ok: true; data: DomainDocumentRow[] } | { ok: false; problems: readonly Problem[] }
	> {
		const pureProblems = searchDocumentsInvariants(input);
		if (pureProblems.length > 0) return { ok: false, problems: pureProblems };

		if (input.forSession) {
			const [me, people] = await Promise.all([
				deps.users.getUserById(ctx.db, ctx.actor),
				Promise.all(
					[...new Set(input.forSession.people)].map((id) => deps.users.getUserById(ctx.db, id)),
				),
			]);
			const teamId = input.forSession.teamId ?? me?.teamIds[0];
			const items = await assembleSessionDocuments(ctx.db, {
				...(teamId ? { teamId } : {}),
				taskDescription: input.forSession.about,
				agentId: ctx.actor,
				agentDiscipline: me?.discipline ?? null,
				personIds: people.flatMap((person) => (person?.kind === "human" ? [person.id] : [])),
			});
			return {
				ok: true,
				data: items.map((item) => ({ ...toDocumentRow(item), parentChain: [...item.parentChain] })),
			};
		}

		const viewer = await resolveViewer(ctx, deps);
		const rows = await searchDocumentRows(ctx.db, toSearchFilter(input), viewer);
		return { ok: true, data: rows.map(toDocumentRow) };
	}

	// -----------------------------------------------------------------------
	// open_document
	// -----------------------------------------------------------------------
	async function openDocumentRun(
		ctx: ActionContext,
		input: OpenDocumentInput,
	): Promise<{ ok: true; data: DocumentView } | { ok: false; problems: readonly Problem[] }> {
		const row = await getDocument(ctx.db, input.id);
		const viewer = await resolveViewer(ctx, deps);
		if (!(row && canReadDocument(viewer.subjects, row))) {
			return {
				ok: false,
				problems: [{ code: "not_found", message: `Document ${input.id} not found` }],
			};
		}

		// The read count bump — after the visibility check, never before, so a
		// refused open counts nothing. Fire-and-forget
		// relative to the response: awaited, but a failure is logged and
		// swallowed rather than failing the read.
		try {
			await bumpRead(ctx.db, row.id, ctx.now);
		} catch (error) {
			logger.error("document read bump failed", {
				documentId: row.id,
				error: error instanceof Error ? error.message : String(error),
			});
		}

		// Re-read rather than hand-incrementing the counters locally — the
		// response then always reflects the row's real state, bump succeeded
		// or not.
		const freshRow = (await getDocument(ctx.db, row.id)) ?? row;
		return { ok: true, data: await assembleDocumentView(ctx, deps, freshRow) };
	}

	// -----------------------------------------------------------------------
	// edit_document — upsert on `id`: absent ⇒ create; present ⇒ edit or create with that id.
	// A scope narrowing writes only the edited document; the cascade writes its descendants.
	// -----------------------------------------------------------------------
	async function editDocumentRun(
		ctx: ActionContext,
		input: EditDocumentInput,
	): Promise<{ ok: true; data: DocumentView } | { ok: false; problems: readonly Problem[] }> {
		// -- 1. the raw, unfiltered upsert probe --
		const rawPrev = input.id ? await getDocument(ctx.db, input.id) : null;
		const viewer = await resolveViewer(ctx, deps);

		let prev: DbDocumentRow | null = null;
		if (input.id && rawPrev) {
			if (!canReadDocument(viewer.subjects, rawPrev)) {
				// an existing-but-invisible id answers exactly `not_found`
				// and creates nothing (never a second row, never a leak).
				return {
					ok: false,
					problems: [{ code: "not_found", message: `Document ${input.id} not found` }],
				};
			}
			prev = rawPrev;
		}

		// -- 2. pure invariants --
		const domainPrev = prev ? toDocumentRow(prev) : null;
		const caller = {
			hasCallingTask: Boolean(ctx.caller?.taskId),
			hasCallingThread: Boolean(ctx.caller?.threadId),
			internal: Boolean(ctx.internal),
		};
		const pureProblems = editDocumentInvariants(input, domainPrev, caller);
		if (pureProblems.length > 0) return { ok: false, problems: pureProblems };

		// -- 3. stale check — the edited document only; a version on a create is
		// ignored, not an error. ------
		if (prev !== null && input.version !== undefined && input.version !== prev.version) {
			return {
				ok: false,
				problems: [
					{
						code: "stale",
						message: "The document changed since you read it — open it again and retry.",
					},
				],
			};
		}

		// -- 4. forcings — derive the written value for every field ------
		const isCreate = prev === null;
		const effectiveAs: DocumentAs = input.as ?? (prev ? documentAs(prev) : "document");

		const effectiveSlot: DocumentSlot =
			effectiveAs === "memory"
				? "ordinary"
				: prev
					? (prev.slot as DocumentSlot)
					: (input.slot ?? "ordinary");

		let effectiveScopeKind: string;
		let effectiveScopeId: string | null;
		if (effectiveAs === "memory") {
			const callerRow = await deps.users.getUserById(ctx.db, ctx.actor);
			const discipline = input.discipline !== undefined ? input.discipline : prev?.discipline;
			if (callerRow?.run) {
				if (discipline) {
					effectiveScopeKind = "factory";
					effectiveScopeId = null;
				} else {
					const derived = await deriveDefaultScope(ctx, deps);
					effectiveScopeKind = derived.scopeKind;
					effectiveScopeId = derived.scopeId;
				}
			} else {
				effectiveScopeKind = "user";
				effectiveScopeId = ctx.actor;
			}
		} else if (input.scopeKind !== undefined) {
			effectiveScopeKind = input.scopeKind;
			// A `user`-scoped write with no `scopeId` defaults to the actor. Without this a
			// `user`-scoped, non-memory row stores `scopeId: null`, which no
			// subject — not even its own writer — ever matches.
			// `team` gets no such default:
			// (`scope_needs_id`) already refuses a team scope with no id before
			// this line is ever reached.
			effectiveScopeId = input.scopeId ?? (input.scopeKind === "user" ? ctx.actor : null);
		} else if (prev) {
			effectiveScopeKind = prev.scopeKind;
			effectiveScopeId = prev.scopeId;
		} else {
			const derived = await deriveDefaultScope(ctx, deps);
			effectiveScopeKind = derived.scopeKind;
			effectiveScopeId = derived.scopeId;
		}

		let effectiveParent: { readonly kind: DocumentParentKind; readonly id: string } | null;
		if (effectiveAs === "memory") {
			effectiveParent = null;
		} else if (input.parent !== undefined) {
			// `null` always means "to the top of the tree" — never a re-stamp of the calling task/thread. An
			// explicit `as:"artifact"` + `parent:null` is refused before this
			// this line is ever reached (`artifact_parent_kind`); an existing
			// artifact edited to `parent:null` with no explicit `as` simply
			// moves to the top and stops being derived as an artifact on the
			// next read (`documentAs` re-derives from the stored `parentKind`).
			effectiveParent = input.parent;
		} else if (prev) {
			effectiveParent =
				prev.parentKind !== null && prev.parentId !== null
					? { kind: prev.parentKind as DocumentParentKind, id: prev.parentId }
					: null;
		} else {
			effectiveParent = effectiveAs === "artifact" ? stampedArtifactParent(ctx) : null;
		}

		const effectiveTitle = input.title ?? prev?.title ?? "";
		const effectiveFormat = input.format ?? prev?.format ?? "markdown";
		const rawBody = input.body ?? prev?.body ?? "";
		const effectiveBody =
			effectiveFormat === "markdown" ? stripLeadingTitleHeading(rawBody, effectiveTitle) : rawBody;
		const effectiveStatus = input.status ?? prev?.status ?? "proposed";
		// Explicit only — never inherited from a parent folder (founder ruling).
		const effectiveDiscipline =
			input.discipline !== undefined ? input.discipline : (prev?.discipline ?? null);
		const effectiveIcon = input.icon !== undefined ? input.icon : (prev?.icon ?? null);
		const bodyChanged = isCreate || effectiveBody !== prev?.body;
		// A parent is only actively (re-)established at create, or when the
		// caller names one — an edit that omits `parent` never moves the
		// document — absent parent means no move.
		const parentActivelySet = isCreate || input.parent !== undefined;

		const id = prev?.id ?? input.id ?? randomUUID();
		const now = ctx.now;

		// -- task/thread parent check — resolved BEFORE the transaction opens.
		// `deps.openParent` crosses to the task/thread module's own action
		// runner, which reads through ITS OWN `ctx.db` — calling it from inside
		// this transaction would issue a second query on the same single
		// PGlite connection while a transaction is already open on it, which
		// never returns (a module reaches another only through the neighbour's
		// actions, never inside a shared transaction — `task-actions.ts`'s
		// `adjustThread`/`openThread` calls are made the same way, before its
		// own transaction opens). The `document`-kind parent stays checked
		// live inside the transaction below (cycle/depth/scope checks need it there).
		if (
			parentActivelySet &&
			effectiveParent !== null &&
			(effectiveParent.kind === "task" || effectiveParent.kind === "thread")
		) {
			const parent = await deps.openParent(ctx, effectiveParent.kind, effectiveParent.id);
			if (!parent.exists) {
				return {
					ok: false,
					problems: [
						{
							code: "parent_not_found",
							message: `No ${effectiveParent.kind} with id '${effectiveParent.id}'.`,
							path: "parent",
						},
					],
				};
			}
		}

		// -- the agent/subscription arm — internal-only (forbidden_parent_kind
		// already refused a client-named one above, in the pure pass), and a
		// plain read against a table this module doesn't own, so resolving it
		// before the transaction opens is safe the same way the task/thread
		// arm above is. A missing agent/subscription is `parent_not_found` on the
		// internal path.
		//
		if (
			parentActivelySet &&
			effectiveParent !== null &&
			(effectiveParent.kind === "agent" || effectiveParent.kind === "subscription")
		) {
			const exists = await deps.systemParentExists(
				ctx.db,
				effectiveParent.kind,
				effectiveParent.id,
			);
			if (!exists) {
				return {
					ok: false,
					problems: [
						{
							code: "parent_not_found",
							message: `No ${effectiveParent.kind} with id '${effectiveParent.id}'.`,
							path: "parent",
						},
					],
				};
			}
		}

		let writtenRow: DbDocumentRow | null = null;
		let pushRow: PushableChange | null = null;
		const cascadeRows: PushableChange[] = [];

		try {
			await ctx.db.transaction(async (tx) => {
				// -- re-checked against LIVE state inside the transaction --
				// (two moves that look legal outside a transaction can together produce a cycle)
				if (parentActivelySet && effectiveParent !== null) {
					if (effectiveParent.kind === "document") {
						const parentRow = await getDocument(tx, effectiveParent.id);
						if (!parentRow) {
							throw new EditRefused([
								{
									code: "parent_not_found",
									message: `No document with id '${effectiveParent.id}'.`,
									path: "parent",
								},
							]);
						}
						if (!canReadDocument(viewer.subjects, parentRow)) {
							throw new EditRefused([
								{
									code: "forbidden_parent",
									message: "You cannot see the document you named as a parent.",
									path: "parent",
								},
							]);
						}
						try {
							await assertParentInvariants(tx, {
								documentId: prev?.id,
								newParentId: effectiveParent.id,
								childScopeKind: effectiveScopeKind,
							});
						} catch (error) {
							if (error instanceof DocumentInvariantError) {
								throw new EditRefused([
									{ code: error.code, message: error.message, path: "parent" },
								]);
							}
							throw error;
						}
					}
					// A `task`/`thread` parent's existence was already checked above,
					// before the transaction opened — and so was an `agent`/
					// `subscription` one, through `deps.systemParentExists` (internal
					// callers only; see the `forbidden_parent_kind` refusal in the
					// pure pass).
				}

				// -- slot check — reachable only at create (a move is refused first by slot constraint) --
				if (isCreate && effectiveSlot !== "ordinary" && effectiveParent !== null) {
					try {
						await assertSlotFree(tx, effectiveParent.kind, effectiveParent.id, effectiveSlot);
					} catch (error) {
						if (error instanceof DocumentInvariantError) {
							throw new EditRefused([{ code: error.code, message: error.message, path: "slot" }]);
						}
						throw error;
					}
				}

				const parentChanged =
					isCreate ||
					(effectiveParent?.kind ?? null) !== (prev?.parentKind ?? null) ||
					(effectiveParent?.id ?? null) !== (prev?.parentId ?? null);
				const position =
					input.position !== undefined
						? input.position
						: parentChanged
							? await nextPositionForParent(
									tx,
									effectiveParent?.kind ?? null,
									effectiveParent?.id ?? null,
								)
							: (prev?.position ?? 0);

				const patch = {
					title: effectiveTitle,
					body: effectiveBody,
					format: effectiveFormat,
					status: effectiveStatus,
					slot: effectiveSlot,
					scopeKind: effectiveScopeKind,
					scopeId: effectiveScopeId,
					discipline: effectiveDiscipline,
					icon: effectiveIcon,
					parentKind: effectiveParent?.kind ?? null,
					parentId: effectiveParent?.id ?? null,
					position,
					updatedBy: ctx.actor,
				};

				if (prev === null) {
					writtenRow = await insertDocument(tx, {
						id,
						...patch,
						version: 1,
						createdAt: now,
						updatedAt: now,
					});
					const { after } = diffFields(id, null, patch);
					const changeId = randomUUID();
					await deps.changes.appendChange(tx, {
						id: changeId,
						object: "document",
						objectId: id,
						kind: "created",
						actor: ctx.actor,
						before: null,
						after: JSON.stringify(after),
						at: now,
					});
					pushRow = {
						id: changeId,
						objectId: id,
						kind: "created",
						actor: ctx.actor,
						before: null,
						after,
						at: now,
					};
				} else {
					const updated = await updateDocument(tx, id, prev.version, patch, now);
					if (!updated) {
						// A true concurrent race between our pre-transaction read and
						// this write — caught here as a
						// belt-and-suspenders backstop over the CAS `WHERE` clause.
						throw new EditRefused([
							{
								code: "stale",
								message: "The document changed since you read it — open it again and retry.",
							},
						]);
					}
					writtenRow = updated;
					const { before, after } = diffFields(id, prev, patch);
					const changeId = randomUUID();
					await deps.changes.appendChange(tx, {
						id: changeId,
						object: "document",
						objectId: id,
						kind: "changed",
						actor: ctx.actor,
						before: JSON.stringify(before),
						after: JSON.stringify(after),
						at: now,
					});
					pushRow = {
						id: changeId,
						objectId: id,
						kind: "changed",
						actor: ctx.actor,
						before,
						after,
						at: now,
					};

					// -- the scope cascade --
					// Only an edit can cascade — a create has no descendants yet. A scope
					// change (kind or id) walks descendants; widening never touches any
					// (`listWiderDescendants` filters on rank). No version check on a child;
					// no visibility filter on the walk — the true tree, not the actor's visible set.
					const scopeChanged =
						effectiveScopeKind !== prev.scopeKind || effectiveScopeId !== prev.scopeId;
					if (scopeChanged) {
						const wider = await listWiderDescendants(tx, id, effectiveScopeKind);
						if (wider.length > 0) {
							await narrowDescendantScope(
								tx,
								wider.map((child) => child.id),
								effectiveScopeKind,
								effectiveScopeId,
								now,
							);
							for (const child of wider) {
								const childBefore = {
									id: child.id,
									scopeKind: child.scopeKind,
									scopeId: child.scopeId,
								};
								const childAfter = {
									id: child.id,
									scopeKind: effectiveScopeKind,
									scopeId: effectiveScopeId,
								};
								const childChangeId = randomUUID();
								// Same actor, same `at` as the parent's own row (rule 4) —
								// this is the parent edit's collateral, not a separate act.
								await deps.changes.appendChange(tx, {
									id: childChangeId,
									object: "document",
									objectId: child.id,
									kind: "changed",
									actor: ctx.actor,
									before: JSON.stringify(childBefore),
									after: JSON.stringify(childAfter),
									at: now,
								});
								cascadeRows.push({
									id: childChangeId,
									objectId: child.id,
									kind: "changed",
									actor: ctx.actor,
									before: childBefore,
									after: childAfter,
									at: now,
								});
							}
						}
					}
				}

				// inside the same transaction, only when body changed.
				if (bodyChanged) {
					await deps.onBodyChanged(tx, id, ctx.actor);
				}
			});
		} catch (error) {
			if (error instanceof EditRefused) {
				return { ok: false, problems: error.problems };
			}
			throw error;
		}

		if (!writtenRow) {
			throw new Error("edit_document: transaction committed without writing a row");
		}
		// Post-commit, once per `changes` row — the parent's and every narrowed
		// child's; each is also one
		// document.created/document.changed object event.
		if (pushRow) {
			const rows = [pushRow, ...cascadeRows];
			pushChanges(deps, rows);
			emitObjectEvents(ctx.eventBus, rows);
		}

		// Never through `open_document.run` — that would count this write as a
		// read — open_document would count this write as a read.
		return { ok: true, data: await assembleDocumentView(ctx, deps, writtenRow) };
	}

	return [
		{ declaration: searchDocumentsDeclaration, run: searchDocumentsRun } as Action,
		{ declaration: openDocumentDeclaration, run: openDocumentRun } as Action,
		{ declaration: editDocumentDeclaration, run: editDocumentRun } as Action,
	];
}
