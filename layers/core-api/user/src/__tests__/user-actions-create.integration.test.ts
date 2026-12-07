/**
 * Proves that `edit_user` without an id (create) honours expected invariants.
 *
 * Real PGlite via `{ db }`; `searchDocuments`/`editDocument` are the real
 * `@hyperidle/document` actions.
 */
import { changes, type HyperIdleDb, users } from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import type {
	EditUserInput,
	OpenUserInput,
	SearchUsersInput,
	UserView,
} from "@hyperidle/domain-model";
import { EventBus } from "@hyperidle/event-bus";
import type { ActionContext } from "../action-types.js";
import { createUserActions, type UserActionsDeps } from "../user-actions.js";
import { NOW, realDocumentActions, runnerFor, seedFounder } from "./_helpers.js";

function buildDeps(): UserActionsDeps {
	const documentActions = realDocumentActions();
	return {
		changes: {
			appendChange: async (exec, row) => {
				const [inserted] = await (exec as HyperIdleDb).insert(changes).values(row).returning();
				if (!inserted) throw new Error("appendChange: insert returned no row");
				return inserted;
			},
			listByIds: async (db, ids) => {
				if (ids.length === 0) return [];
				const rows = await db.select().from(changes);
				return rows.filter((r) => ids.includes(r.id));
			},
		},
		searchDocuments: runnerFor(documentActions, "search_documents"),
		editDocument: runnerFor(documentActions, "edit_document"),
		onPluginPartEdited: async () => {},
	};
}

function ctxFor(db: HyperIdleDb, actor: string): ActionContext {
	return { actor, db, eventBus: new EventBus(), now: NOW };
}

function actionsFor(deps: UserActionsDeps) {
	const actions = createUserActions(deps);
	return {
		searchUsers: runnerFor<SearchUsersInput, unknown>(actions, "search_users"),
		openUser: runnerFor<OpenUserInput, UserView>(actions, "open_user"),
		editUser: runnerFor<EditUserInput, UserView>(actions, "edit_user"),
	};
}

describe("edit_user — the welcome screen's first person is the founder", () => {
	test("a fresh database's first human is created with role 'founder'", async ({ db }) => {
		const deps = buildDeps();
		const { editUser } = actionsFor(deps);

		// No seedFounder: this is a genuinely empty database.
		const result = await editUser(ctxFor(db, "u-nobody"), {
			kind: "human",
			name: "Ada",
			teams: ["Welcome Team"],
		});
		expect(result.ok).toBe(true);
		if (!result.ok) return;
		expect(result.data.user?.role).toBe("founder");
	});
});

describe("edit_user — creates a person with a team", () => {
	test("person is created and open_user finds them", async ({ db }) => {
		await seedFounder(db);
		const deps = buildDeps();
		const { editUser, openUser } = actionsFor(deps);

		const result = await editUser(ctxFor(db, "u-founder"), {
			kind: "human",
			name: "Grace",
			teams: ["Grace's Team"],
		});

		expect(result.ok).toBe(true);
		if (!result.ok) return;
		expect(result.data.user?.name).toBe("Grace");
		expect(result.data.user?.teams[0]?.name).toBe("Grace's Team");

		const personId = result.data.user?.id as string;
		const reopened = await openUser(ctxFor(db, personId), {});
		expect(reopened.ok).toBe(true);
		if (!reopened.ok) return;
		expect(reopened.data.user?.id).toBe(personId);
	});
});

describe("search_users — run row visibility", () => {
	test("run-inclusive discovery keeps named agents and new runs after 500 runs", async ({ db }) => {
		await seedFounder(db);
		const { searchUsers } = actionsFor(buildDeps());
		const oldRuns = Array.from({ length: 500 }, (_, i) => ({
			id: `older-run-${i}`,
			kind: "ai",
			role: "agent",
			status: "active",
			name: "Claude for Ada",
			run: true,
			createdAt: NOW,
		}));
		await db
			.insert(users)
			.values([
				...oldRuns,
				{ ...oldRuns[0]!, id: "new-run", name: "Claude for Zoe" },
				{ ...oldRuns[0]!, id: "named", name: "Writer", run: false },
			]);

		const result = await searchUsers(ctxFor(db, "u-founder"), { kind: "ai", runs: true });
		if (!result.ok) throw new Error("User search failed");
		const ids = new Set((result.data as Array<{ id: string }>).map((user) => user.id));
		expect([ids.has("new-run"), ids.has("named")]).toEqual([true, true]);
	});

	test("search_users{} never returns a run row", async ({ db }) => {
		await seedFounder(db);
		const deps = buildDeps();
		const { editUser, searchUsers } = actionsFor(deps);

		// Create a run user via edit_user (kind ai, run:true)
		const runResult = await editUser(ctxFor(db, "u-founder"), {
			kind: "ai",
			name: "Claude for Founder",
			teams: ["Test Team"],
			run: true,
		});
		expect(runResult.ok).toBe(true);
		const runId = runResult.ok ? runResult.data.user?.id : undefined;
		expect(runId).toBeTruthy();

		// Default search must not return the run
		const all = await searchUsers(ctxFor(db, "u-founder"), {});
		expect(all.ok).toBe(true);
		if (!all.ok) return;
		const ids = (all.data as Array<{ id: string }>).map((u) => u.id);
		expect(ids).not.toContain(runId);
	});

	test("search_users{runs:true} includes the run row", async ({ db }) => {
		await seedFounder(db);
		const deps = buildDeps();
		const { editUser, searchUsers } = actionsFor(deps);

		const runResult = await editUser(ctxFor(db, "u-founder"), {
			kind: "ai",
			name: "Claude for Founder",
			teams: ["Test Team"],
			run: true,
		});
		expect(runResult.ok).toBe(true);
		const runId = runResult.ok ? runResult.data.user?.id : undefined;

		const withRuns = await searchUsers(ctxFor(db, "u-founder"), { runs: true });
		expect(withRuns.ok).toBe(true);
		if (!withRuns.ok) return;
		const ids = (withRuns.data as Array<{ id: string }>).map((u) => u.id);
		expect(ids).toContain(runId);
	});

	test("search_users{ids:[runId]} returns the run row even without runs:true", async ({ db }) => {
		await seedFounder(db);
		const deps = buildDeps();
		const { editUser, searchUsers } = actionsFor(deps);

		const runResult = await editUser(ctxFor(db, "u-founder"), {
			kind: "ai",
			name: "Claude for Founder",
			teams: ["Test Team"],
			run: true,
		});
		expect(runResult.ok).toBe(true);
		const runId = runResult.ok ? (runResult.data.user?.id as string) : "";

		const byId = await searchUsers(ctxFor(db, "u-founder"), { ids: [runId] });
		expect(byId.ok).toBe(true);
		if (!byId.ok) return;
		const ids = (byId.data as Array<{ id: string }>).map((u) => u.id);
		expect(ids).toContain(runId);
	});

	test("creating a run row with kind 'human' is refused", async ({ db }) => {
		await seedFounder(db);
		const deps = buildDeps();
		const { editUser } = actionsFor(deps);

		const result = await editUser(ctxFor(db, "u-founder"), {
			kind: "human",
			name: "Person",
			teams: ["Test Team"],
			run: true,
		});
		expect(result.ok).toBe(false);
		if (result.ok) return;
		expect(result.problems.some((p) => p.code === "run_for_agents")).toBe(true);
	});
});
