/**
 * The layer's own composition for the action mechanism: wires
 * `@hyperidle/task`'s `createTaskActions`, `@hyperidle/thread`'s
 * `createThreadActions` and `@hyperidle/settings`'s `createPlatformActions`
 * deps to the real Services, and returns the ONE composed list every
 * projection (HTTP, MCP, UI) reads.
 */
import { appendChange, listChanges } from "@hyperidle/changes";
import type { HyperIdleDb, User, WriteExecutor } from "@hyperidle/db";
import { createLogger } from "@hyperidle/diagnostics";
import {
	createDocumentActions,
	type DocumentActionsDeps,
	getDocument,
	listReadableDocumentIds,
} from "@hyperidle/document";
import type {
	ActionResult,
	AdjustThreadInput,
	DocumentRow,
	DocumentView,
	EditDocumentInput,
	EditTaskInput,
	OpenThreadInput,
	SearchDocumentsInput,
	TaskView,
	ThreadView,
} from "@hyperidle/domain-model";
import { SYSTEM_ACTOR_ID } from "@hyperidle/domain-model";
import { createSessionActions, type SessionActionsDeps } from "@hyperidle/session";
import { createPlatformActions, markDetached, type PlatformActionsDeps } from "@hyperidle/settings";
import {
	addTaskTokens,
	createTaskActions,
	list as listTasks,
	type TaskActionsDeps,
	taskDispatchAttemptStore,
	transitionTaskToInProgress,
} from "@hyperidle/task";
import {
	addRunToThread,
	createThreadActions,
	listMessages,
	listThreads,
	type ThreadActionsDeps,
} from "@hyperidle/thread";
import {
	createUserActions,
	createWorkflowActions,
	deleteWorkflows,
	findUser,
	fireStep,
	getGlobalTeam,
	getStep,
	getTeam,
	getWorkflow,
	type InboxTell,
	insertStep,
	insertUser,
	insertUserIfAbsent,
	insertWorkflow,
	isRunnableAgent,
	listFollows,
	listUsers,
	nextCronMatch,
	parseCron,
	replaceSteps,
	setAgentsStatus,
	setUserTeams,
	setWorkflowsPaused,
	tellUser,
	updateUser,
	updateWorkflow,
	type WorkflowFireDeps,
} from "@hyperidle/user";
import type { Action, ActionContext, SearchDocumentsRunFn } from "./action.js";

const composeLogger = createLogger({ pkg: "core-api.compose" });

/** A person's step: tell them in the task's own conversation that it is theirs. */
export function askPersonFor(
	searchTasks: (
		ctx: ActionContext,
		input: { readonly ids: readonly string[] },
	) => Promise<
		import("@hyperidle/domain-model").ActionResult<readonly { readonly threadId: string }[]>
	>,
	sendMessage: (
		ctx: ActionContext,
		input: import("@hyperidle/domain-model").SendMessageInput,
	) => Promise<import("@hyperidle/domain-model").ActionResult<unknown>>,
): import("@hyperidle/user").WorkflowFireDeps["askPerson"] {
	return async (ctx, taskId, userId) => {
		const found = await searchTasks(ctx, { ids: [taskId] });
		const threadId = found.ok ? found.data[0]?.threadId : undefined;
		const person = await findUser(ctx.db, { id: userId });
		if (!(threadId && person)) {
			composeLogger.error("workflow person step: no thread or person", { taskId, userId });
			return;
		}
		const sourceText = `@${person.name}`;
		const sent = await sendMessage(ctx, {
			threadId,
			text: `${sourceText} this step is yours.`,
			refs: [{ kind: "mention", identityId: userId, displayName: person.name, sourceText }],
		});
		if (!sent.ok)
			composeLogger.error("workflow person step: message refused", {
				taskId,
				problems: sent.problems,
			});
	};
}

/**
 * The team-then-any-human ladder `send_message`'s no-target fallback needs —
 * first by `(createdAt, id)` so a team with two humans still resolves to
 * exactly one.
 */
async function soleHumanForAgent(exec: WriteExecutor, agentId: string): Promise<User | undefined> {
	const byCreated = (a: User, b: User): number =>
		a.createdAt === b.createdAt ? a.id.localeCompare(b.id) : a.createdAt.localeCompare(b.createdAt);
	const agent = await findUser(exec, { id: agentId });
	if (agent && agent.teamIds.length > 0) {
		const teamHumans = await listUsers(exec, { kind: "human", teamIds: [...agent.teamIds] });
		if (teamHumans.length > 0) return [...teamHumans].sort(byCreated)[0];
	}
	const anyHumans = await listUsers(exec, { kind: "human" });
	return [...anyHumans].sort(byCreated)[0];
}

/** An agent's inbox row, written only for an agent that can run; its runner is nudged. False → nobody was told. */
function agentInbox(
	wsPush: ((topic: string, envelope: unknown) => void) | undefined,
): (db: HyperIdleDb, tell: InboxTell) => Promise<boolean> {
	return async (db, tell) => {
		const agent = await findUser(db, { id: tell.userId });
		if (!(agent && isRunnableAgent(agent))) return false;
		await tellUser(db, tell, new Date().toISOString(), wsPush);
		return true;
	};
}

/** Unconditional stop row for any ai owner — skips the runnable check so a runner that switched off mid-run still receives the stop. */
function agentInboxAlways(
	wsPush: ((topic: string, envelope: unknown) => void) | undefined,
): (db: HyperIdleDb, tell: InboxTell) => Promise<void> {
	return async (db, tell) => {
		const agent = await findUser(db, { id: tell.userId });
		if (agent?.kind !== "ai") return;
		await tellUser(db, tell, new Date().toISOString(), wsPush);
	};
}

async function createProgramRun(
	exec: WriteExecutor,
	{
		id,
		teamId,
		actorId,
		program,
		discipline,
		sourceDocumentId,
		now,
	}: Parameters<ThreadActionsDeps["users"]["createRun"]>[1],
): Promise<void> {
	const team = teamId ? await getTeam(exec, { id: teamId }) : await getGlobalTeam(exec);
	const actor = await findUser(exec, { id: actorId });
	const owner =
		actor?.kind === "human"
			? actor
			: actor?.ownerUserId
				? await findUser(exec, { id: actor.ownerUserId })
				: undefined;
	const ownerLabel = owner ? owner.name.trim().split(/\s+/)[0] : team?.name;
	const programDisplay = program.charAt(0).toUpperCase() + program.slice(1).toLowerCase();
	await insertUser(exec, {
		id,
		kind: "ai",
		name: `${programDisplay} for ${ownerLabel || "Team"}`,
		role: "agent",
		status: "active",
		createdAt: now,
		run: true,
		program,
		discipline:
			discipline ??
			(sourceDocumentId ? (await getDocument(exec, sourceDocumentId))?.discipline : null) ??
			null,
		ownerUserId: owner?.id ?? null,
		agentCategory: owner ? "individual" : "team",
	});
	if (team) await setUserTeams(exec, id, [team.id]);
}

async function taskTitlesByThread(
	exec: WriteExecutor,
	threadIds: readonly string[],
): Promise<ReadonlyMap<string, string>> {
	const tasks = await listTasks(exec, "task", { threadIds });
	const threadByTask = new Map(tasks.map((t) => [t.id, t.threadId]));
	const titles = new Map<string, string>();
	for (const t of tasks) {
		if (t.parentTaskId && threadByTask.get(t.parentTaskId) === t.threadId) continue;
		if (!titles.has(t.threadId)) titles.set(t.threadId, t.title);
	}
	return titles;
}

async function retireRun(exec: WriteExecutor, id: string): Promise<boolean> {
	const user = await findUser(exec, { id });
	if (!user?.run) return false;
	await updateUser(exec, id, { status: "retired" });
	return true;
}

export async function readableDocumentIds(
	exec: WriteExecutor,
	actor: string,
	ids: readonly string[],
): Promise<ReadonlySet<string>> {
	if (!ids.length) return new Set();
	const owned = await listUsers(exec, { ownerUserId: actor });
	return listReadableDocumentIds(exec, ids, [actor, ...owned.map((u) => u.id)]);
}

async function visibleThreads(db: HyperIdleDb, actor: string, ids: readonly string[]) {
	if (!ids.length) return new Set<string>();
	const rows = await listThreads(db, { ids: [...ids], includeDeleted: false });
	const allowed = await readableDocumentIds(
		db,
		actor,
		rows.filter((r) => r.hostKind === "document").map((r) => r.hostId),
	);
	return new Set(
		rows.filter((r) => r.hostKind !== "document" || allowed.has(r.hostId)).map((r) => r.id),
	);
}

function buildThreadActionsDeps(
	bindings: { readonly wsPush?: (topic: string, envelope: unknown) => void },
	searchDocuments: SearchDocumentsRunFn,
	moveTaskToReview: ThreadActionsDeps["moveTaskToReview"],
	withdrawReview: ThreadActionsDeps["withdrawReview"],
	settleTaskAfterVerdict: SettleTaskAfterVerdict,
): ThreadActionsDeps {
	return {
		readableDocumentIds,
		changes: { appendChange },
		users: {
			getUserById: (exec, id) => findUser(exec, { id }),
			listByIds: (exec, ids) => listUsers(exec, { ids: [...ids] }),
			listEveryone: (exec) => listUsers(exec),
			soleHumanForAgent,
			createRun: createProgramRun,
			retireRun,
		},
		searchDocuments,
		org: { getTeam: (exec, q) => getTeam(exec, q) },
		taskTitles: taskTitlesByThread,
		inbox: { tellAgent: agentInbox(bindings.wsPush) },
		moveTaskToReview,
		withdrawReview,
		settleTaskAfterVerdict,
		...(bindings.wsPush ? { wsPush: bindings.wsPush } : {}),
	};
}

function buildTaskActionsDeps(
	wsPush: ((topic: string, envelope: unknown) => void) | undefined,
	adjustThread: (ctx: ActionContext, input: AdjustThreadInput) => Promise<ActionResult<ThreadView>>,
	openThread: (ctx: ActionContext, input: OpenThreadInput) => Promise<ActionResult<ThreadView>>,
	searchDocuments: SearchDocumentsRunFn,
): TaskActionsDeps {
	return {
		changes: { appendChange },
		inbox: { tellAgent: agentInbox(wsPush), tellAgentAlways: agentInboxAlways(wsPush) },
		users: {
			getUserById: (exec, id) => findUser(exec, { id }),
			createRun: createProgramRun,
			retireRun,
		},
		searchDocuments,
		adjustThread,
		openThread,
		addRunToThread: (exec, ctx, threadId, runId) =>
			addRunToThread(exec, ctx, threadId, runId, {
				readableDocumentIds,
				changes: { appendChange },
				...(wsPush ? { wsPush } : {}),
			}),
		listAsksForThreads: async (db, threadIds, actor) => {
			const visible = await visibleThreads(db, actor, threadIds);
			if (!visible.size) return [];
			return listMessages(db, {
				threadIds: [...visible],
				types: ["review", "questionnaire"],
			});
		},
	};
}

/**
 * Runner lookup by declaration name, structurally typed — same shape
 * `createActionsRouter` loops over. Generic over both the input and output type
 * so every call site (`adjust_thread`/`open_thread` sharing `ThreadView`,
 * `open_task` returning `TaskView`) can be looked up here through the one function.
 */
export function runnerFor<I, O>(
	actions: readonly Action[],
	name: string,
): (ctx: ActionContext, input: I) => Promise<ActionResult<O>> {
	const found = actions.find((a) => a.declaration.name === name);
	if (!found) throw new Error(`buildCoreActions: no "${name}" action in the composed list`);
	return found.run as (ctx: ActionContext, input: I) => Promise<ActionResult<O>>;
}

// @lore: lazy to break build-order cycle (task/thread need search_documents, document needs open_task/open_thread) — do NOT eagerly resolve at build time
function lazySearchDocuments(getDocumentActions: () => readonly Action[]): SearchDocumentsRunFn {
	return (ctx, input) =>
		runnerFor<SearchDocumentsInput, DocumentRow[]>(getDocumentActions(), "search_documents")(
			ctx,
			input,
		);
}

// @lore: resolved lazily — task actions are built after thread actions, yet a review card must move its task to review
function lazyMoveTaskToReview(
	getTaskActions: () => readonly Action[],
): ThreadActionsDeps["moveTaskToReview"] {
	return async (taskId, reviewId, ctx) => {
		const editTask = runnerFor<EditTaskInput, TaskView>(getTaskActions(), "edit_task");
		await editTask(
			{ ...ctx, internal: true },
			{ id: taskId, state: "review", reviewMessageId: reviewId },
		);
		// non-ok silently ignored: task may already be in a terminal state
	};
}

/** A card its task waited on became a plain message: the task goes back to work. */
function lazyWithdrawReview(
	getTaskActions: () => readonly Action[],
): ThreadActionsDeps["withdrawReview"] {
	return async (taskId, reviewId, ctx) => {
		const taskActions = getTaskActions();
		const opened = await runnerFor<{ readonly id: string }, TaskView>(taskActions, "open_task")(
			ctx,
			{ id: taskId },
		);
		const task = opened.ok ? opened.data.task : undefined;
		if (task?.state !== "review" || task.reviewMessageId !== reviewId) return;
		await runnerFor<EditTaskInput, TaskView>(taskActions, "edit_task")(
			{ ...ctx, internal: true },
			{ id: taskId, state: "in_progress" },
		);
	};
}

type SettleTaskAfterVerdict = (
	taskId: string,
	decision: "approve" | "reject",
	tellAsker: () => Promise<boolean>,
	ctx: ActionContext,
	reviewId: string,
) => Promise<boolean>;

/**
 * A person's verdict on a task in review settles the task on its own, so nothing waits on an agent to move it.
 * Approve ticks the open review lines. A resumed agent carries the task on (it closes through its session ending);
 * with no agent coming back the task closes here once nothing else is open. Reject sends it back to work.
 */
function lazySettleTaskAfterVerdict(
	getTaskActions: () => readonly Action[],
): SettleTaskAfterVerdict {
	return async (taskId, decision, tellAsker, ctx, reviewId) => {
		const taskActions = getTaskActions();
		const openTask = runnerFor<{ readonly id: string }, TaskView>(taskActions, "open_task");
		const editTask = runnerFor<EditTaskInput, TaskView>(taskActions, "edit_task");
		const opened = await openTask(ctx, { id: taskId });
		// non-ok or not in review: the task is gone or already moved on. Only a verdict on the card
		// the task waits on moves it; any other is just a reply.
		if (
			!opened.ok ||
			opened.data.task.state !== "review" ||
			opened.data.task.reviewMessageId !== reviewId
		)
			return false;
		const agentResumes = await tellAsker();
		if (decision === "reject") {
			await editTask({ ...ctx, internal: true }, { id: taskId, state: "in_progress" });
			return agentResumes;
		}
		const doneWhen = opened.data.task.doneWhen.map((l) =>
			l.by === "review" && l.state === "open" ? { ...l, state: "met" as const } : l,
		);
		await editTask(
			{ ...ctx, internal: true },
			{
				id: taskId,
				doneWhen,
				state: !agentResumes && doneWhen.every((l) => l.state === "met") ? "done" : "in_progress",
			},
		);
		return agentResumes;
	};
}

// document's openParent port — existence of a task/thread parent; task arm also reads teamId, thread arm does not.
function buildOpenParent(
	taskActions: readonly Action[],
	threadActions: readonly Action[],
): DocumentActionsDeps["openParent"] {
	const openTask = runnerFor<{ readonly id: string }, TaskView>(taskActions, "open_task");
	const openThread = runnerFor<OpenThreadInput, ThreadView>(threadActions, "open_thread");
	return async (ctx, kind, id) => {
		if (kind === "task") {
			const result = await openTask(ctx, { id });
			return result.ok ? { exists: true, teamId: result.data.task.teamId } : { exists: false };
		}
		const result = await openThread(ctx, { id });
		return result.ok ? { exists: true } : { exists: false };
	};
}

// document's systemParentExists port — an agent, or the workflow step a prompt belongs to; internal path only.
const systemParentExists: DocumentActionsDeps["systemParentExists"] = async (exec, kind, id) => {
	if (kind === "agent") return (await findUser(exec, { id })) !== undefined;
	return (await getStep(exec, id)) !== undefined;
};

// document's followersOf port — who follows one document, read from the user module's follows.
const followersOf: DocumentActionsDeps["followersOf"] = async (exec, documentId) =>
	(await listFollows(exec, { objectId: documentId })).map((f) => f.userId);

// document's deps. wsPush is optional — absent in test compositions that don't need WS pushes.
function buildDocumentActionsDeps(
	taskActions: readonly Action[],
	threadActions: readonly Action[],
	wsPush?: (topic: string, envelope: unknown) => void,
): DocumentActionsDeps {
	return {
		changes: { appendChange },
		users: {
			getUserById: (exec, id) => findUser(exec, { id }),
			listOwnedBy: (exec, ownerId) => listUsers(exec, { ownerUserId: ownerId }),
		},
		org: { getTeam: (exec, q) => getTeam(exec, q) },
		openParent: buildOpenParent(taskActions, threadActions),
		systemParentExists,
		followersOf,
		// bound to the settings package's contribution tracker — a
		// document's `body` changing detaches it from the plugin that seeded it.
		onBodyChanged: (exec, documentId, actor) =>
			markDetached(exec, {
				kind: "document",
				entityId: documentId,
				ts: new Date().toISOString(),
				by: actor,
			}),
		...(wsPush ? { wsPush } : {}),
	};
}

/**
 * `platform`'s deps: `editDocument`/`searchDocuments`
 * are extracted from the already-built `documentActions` through `runnerFor`
 * — no lazy binding needed here (unlike `document`'s own `searchDocuments`
 * closure), because `platform` is built AFTER `document`, never before.
 * Everything else outside `@hyperidle/settings`'s own three tables — an
 * agent is a `users` row, a workflow is a `workflows` row — is
 * bound to the real function, because `@hyperidle/settings` may not import
 * `@hyperidle/user`.
 *
 */
function buildPlatformActionsDeps(
	documentActions: readonly Action[],
	options: Pick<PlatformActionsDeps, "pluginsBaseDir" | "bundledPluginsDir" | "sharedServer">,
): PlatformActionsDeps {
	return {
		teams: { exists: async (exec, teamId) => (await getTeam(exec, { id: teamId })) !== undefined },
		viewerTeamIds: async (exec, actorId) => (await findUser(exec, { id: actorId }))?.teamIds ?? [],
		agents: {
			insertIfAbsent: (exec, values, teamId) => insertUserIfAbsent(exec, values, teamId),
			setStatus: (exec, ids, status) => setAgentsStatus(exec, ids, status),
			list: (exec, ids) => listUsers(exec, { ids: [...ids] }),
			restore: (exec, id, values) => updateUser(exec as HyperIdleDb, id, values),
		},
		// A plugin's workflow is a routine: a workflow with one step that keeps the workflow's id.
		workflows: {
			insert: async (exec, values, opts) => {
				const nextRunAt =
					values.schedule !== null
						? nextCronMatch(parseCron(values.schedule), new Date(values.createdAt)).toISOString()
						: null;
				await insertWorkflow(
					exec,
					{
						id: values.id,
						teamId: values.teamId,
						name: values.name,
						paused: false,
						createdAt: values.createdAt,
						updatedAt: values.createdAt,
					},
					opts,
				);
				await insertStep(
					exec,
					{
						id: values.id,
						workflowId: values.id,
						position: 0,
						who: JSON.stringify({ type: "agent", agentId: values.agentId }),
						event: values.event,
						schedule: values.schedule,
						filter: values.filter,
						nextRunAt,
						createdAt: values.createdAt,
						updatedAt: values.createdAt,
					},
					opts,
				);
			},
			setLive: (exec, ids, live) => setWorkflowsPaused(exec, ids, !live, new Date().toISOString()),
			remove: (exec, ids) => deleteWorkflows(exec, ids),
			get: async (exec, id) => {
				const found = await getStep(exec, id);
				const step = found?.workflowId === id ? found : undefined;
				if (!(step || (await getWorkflow(exec, id)))) return undefined;
				let agentId = "";
				try {
					const who = JSON.parse(step?.who ?? "null") as { type: string; agentId?: string };
					if (who?.type === "agent" && who.agentId) agentId = who.agentId;
				} catch {
					/* noop */
				}
				return {
					label: step?.event ?? step?.schedule ?? "",
					userId: agentId,
					event: step?.event ?? null,
					schedule: step?.schedule ?? null,
					filter: step?.filter ?? null,
				};
			},
			restore: async (exec, id, values) => {
				const now = new Date();
				const before = await getStep(exec, id);
				await replaceSteps(exec, id, [
					{
						id,
						workflowId: id,
						position: 0,
						who: JSON.stringify({ type: "agent", agentId: values.agentId }),
						event: values.event,
						schedule: values.schedule,
						filter: values.filter,
						nextRunAt:
							values.schedule === null
								? null
								: nextCronMatch(parseCron(values.schedule), now).toISOString(),
						createdAt: before?.createdAt ?? now.toISOString(),
						updatedAt: now.toISOString(),
					},
				]);
				await updateWorkflow(exec, id, {
					paused: values.paused,
					updatedAt: now.toISOString(),
				});
			},
		},
		editDocument: runnerFor<EditDocumentInput, DocumentView>(documentActions, "edit_document"),
		searchDocuments: runnerFor<SearchDocumentsInput, DocumentRow[]>(
			documentActions,
			"search_documents",
		),
		...(options.pluginsBaseDir ? { pluginsBaseDir: options.pluginsBaseDir } : {}),
		...(options.bundledPluginsDir ? { bundledPluginsDir: options.bundledPluginsDir } : {}),
		sharedServer: options.sharedServer,
	};
}

function buildUserActionsDeps(
	documentActions: readonly Action[],
	getRunnerConnectionCount?: (agentId: string, ownerId?: string | null) => number,
): import("@hyperidle/user").UserActionsDeps {
	return {
		changes: {
			appendChange,
			listByIds: async (db, ids, actor) => {
				const rows = await listChanges(db, { ids });
				const visible = await visibleThreads(
					db,
					actor,
					rows.filter((r) => r.object === "thread").map((r) => r.objectId),
				);
				return rows.filter((r) => r.object !== "thread" || visible.has(r.objectId));
			},
		},
		editDocument: runnerFor<EditDocumentInput, DocumentView>(documentActions, "edit_document"),
		searchDocuments: runnerFor<SearchDocumentsInput, DocumentRow[]>(
			documentActions,
			"search_documents",
		),
		onPluginPartEdited: (exec, kind, entityId, actor, at) =>
			markDetached(exec, { kind, entityId, ts: at, by: actor }),
		...(getRunnerConnectionCount ? { getRunnerConnectionCount } : {}),
	};
}

/**
 * `buildCoreActions` — the composed `readonly Action[]` every loop (HTTP
 * router, MCP tool adapter, the UI's `call()`, the governance rule) reads.
 *
 * Thread actions are built FIRST — the task bag needs `adjust_thread`'s
 * runner and the thread bag needs no task action (it reads task titles
 * straight from the task store). `document` is built next — it needs `open_task`/
 * `open_thread`, both already real arrays by then.
 * `platform` is built fourth, after `document` — it needs `edit_document`/
 * `search_documents`, already real by then. `user` is built FIFTH, after
 * `platform` — it needs the same two document runners,
 * already real by then too. The returned array's own order is irrelevant.
 */
export function buildCoreActions(bindings: {
	readonly wsPush?: (topic: string, envelope: unknown) => void;
	readonly pluginsBaseDir?: string;
	readonly bundledPluginsDir?: string;
	readonly sharedServer?: boolean;
	readonly getRunnerConnectionCount?: (agentId: string, ownerId?: string | null) => number;
}): readonly Action[] {
	let documentActions: readonly Action[] = [];
	let taskActionsForThread: readonly Action[] = [];
	const searchDocuments = lazySearchDocuments(() => documentActions);
	const moveTaskToReview = lazyMoveTaskToReview(() => taskActionsForThread);
	const settleTaskAfterVerdict = lazySettleTaskAfterVerdict(() => taskActionsForThread);
	const threadActions = createThreadActions(
		buildThreadActionsDeps(
			bindings,
			searchDocuments,
			moveTaskToReview,
			lazyWithdrawReview(() => taskActionsForThread),
			settleTaskAfterVerdict,
		),
	) as readonly Action[];
	const adjustThread = runnerFor<AdjustThreadInput, ThreadView>(threadActions, "adjust_thread");
	const openThread = runnerFor<OpenThreadInput, ThreadView>(threadActions, "open_thread");
	const taskActions = createTaskActions(
		buildTaskActionsDeps(bindings.wsPush, adjustThread, openThread, searchDocuments),
	) as readonly Action[];
	taskActionsForThread = taskActions;
	documentActions = createDocumentActions(
		buildDocumentActionsDeps(taskActions, threadActions, bindings.wsPush),
	) as readonly Action[];
	const platformActions = createPlatformActions(
		buildPlatformActionsDeps(documentActions, bindings),
	) as readonly Action[];
	const userActions = createUserActions(
		buildUserActionsDeps(documentActions, bindings.getRunnerConnectionCount),
	) as readonly Action[];
	const workflowActions = createWorkflowActions({
		editDocument: runnerFor<EditDocumentInput, DocumentView>(documentActions, "edit_document"),
		searchDocuments: runnerFor<SearchDocumentsInput, DocumentRow[]>(
			documentActions,
			"search_documents",
		),
		onPluginPartEdited: (exec, kind, entityId, actor, at) =>
			markDetached(exec, { kind, entityId, ts: at, by: actor }),
		runStep: async (ctx, workflow, step) => {
			const ran = await fireStep(
				{ ...ctx, actor: SYSTEM_ACTOR_ID, internal: true },
				workflow,
				step,
				{
					editTask: runnerFor<EditTaskInput, TaskView>(
						taskActions,
						"edit_task",
					) as WorkflowFireDeps["editTask"],
					searchDocuments: runnerFor<SearchDocumentsInput, DocumentRow[]>(
						documentActions,
						"search_documents",
					),
					askPerson: askPersonFor(
						runnerFor(taskActions, "search_tasks"),
						runnerFor(threadActions, "send_message"),
					),
				},
				`run by hand by ${ctx.actor}`,
			);
			return ran.ok ? { ok: true, data: undefined } : { ok: false, problems: [...ran.problems] };
		},
	}) as readonly Action[];
	const sessionDeps: SessionActionsDeps = {
		visibleThreads,
		task: {
			transitionToInProgress: (exec, taskId, now) => transitionTaskToInProgress(exec, taskId, now),
			mergeTokens: (exec, taskId, tokensJson, now) => addTaskTokens(exec, taskId, tokensJson, now),
		},
		attempt: {
			markRunning: (exec, taskId, agentId, now) =>
				taskDispatchAttemptStore.markRunning(exec, taskId, agentId, now),
			markEnded: (exec, taskId, agentId, status, now) =>
				taskDispatchAttemptStore.markEnded(exec, taskId, agentId, status, now),
		},
		agents: {
			findAgent: async (db, id) => {
				const row = await findUser(db, { id });
				if (row?.kind !== "ai") return undefined;
				return { ownerUserId: row.ownerUserId ?? null, teamIds: row.teamIds };
			},
			findActorTeamIds: async (db, actorId) => {
				const row = await findUser(db, { id: actorId });
				return row?.teamIds ?? [];
			},
		},
		inbox: {
			// @lore: tellUser not bare insertInboxRow — nudges the runner's WS subscriber so stop acts within seconds, not on the next 30-second sweep
			insertStopRow: async (db, agentId, sessionId) => {
				await tellUser(
					db,
					{
						userId: agentId,
						reason: "stop",
						key: `stop-session:${sessionId}`,
						objectId: sessionId,
					},
					new Date().toISOString(),
					bindings.wsPush,
				);
			},
		},
		...(bindings.wsPush ? { notify: { push: bindings.wsPush } } : {}),
	};
	const sessionActions = createSessionActions(sessionDeps) as readonly Action[];
	return [
		...taskActions,
		...threadActions,
		...documentActions,
		...platformActions,
		...userActions,
		...workflowActions,
		...sessionActions,
	];
}

/**
 * A minimal, standalone document action list — never `buildCoreActions`'s
 * composed HTTP/MCP list — for the callers that need
 * `search_documents`/`edit_document` outside that list (the eval tools).
 * `openParent` is honestly
 * unreachable here: it fires only from `edit_document` when the caller's
 * `parent.kind` is `"task"`/`"thread"`, and this caller never parents a
 * document that way (an agent identity document is agent-parented). Throws
 * rather than fabricating a result if that invariant is ever broken.
 */
function buildStandaloneDocumentActions(): readonly Action[] {
	return createDocumentActions({
		changes: { appendChange },
		users: {
			getUserById: (exec, id) => findUser(exec, { id }),
			listOwnedBy: (exec, ownerId) => listUsers(exec, { ownerUserId: ownerId }),
		},
		org: { getTeam: (exec, q) => getTeam(exec, q) },
		openParent: () => {
			throw new Error(
				"buildStandaloneDocumentActions: openParent is unreachable — this composition never parents a document to a task or thread",
			);
		},
		systemParentExists,
		followersOf,
		onBodyChanged: (exec, documentId, actor) =>
			markDetached(exec, {
				kind: "document",
				entityId: documentId,
				ts: new Date().toISOString(),
				by: actor,
			}),
	}) as readonly Action[];
}

/**
 * `search_documents` and `edit_document`, standalone (see
 * `buildStandaloneDocumentActions` above).
 */
export function buildStandaloneDocumentRunners(): {
	readonly searchDocuments: SearchDocumentsRunFn;
	readonly editDocument: (
		ctx: ActionContext,
		input: EditDocumentInput,
	) => Promise<ActionResult<DocumentView>>;
} {
	const documentActions = buildStandaloneDocumentActions();
	return {
		searchDocuments: runnerFor<SearchDocumentsInput, DocumentRow[]>(
			documentActions,
			"search_documents",
		),
		editDocument: runnerFor<EditDocumentInput, DocumentView>(documentActions, "edit_document"),
	};
}

/**
 * `search_documents` alone, standalone — `tools/eval`'s scenario runners
 * (never edit a document) only ever need this one
 * runner.
 */
export function createStandaloneSearchDocuments(): SearchDocumentsRunFn {
	return buildStandaloneDocumentRunners().searchDocuments;
}
