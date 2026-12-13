/**
 * The document module's write half — `edit_document` (architecture.md §3.5,
 * §3.6, §4.1's forcings, §4.2, §4.3, §6.3, §7). Real PGlite via the `{ db }`
 * fixture. `deps.users`/`deps.org`/`deps.changes` are backed by real queries
 * against the real tables — no stub of the visibility predicate or the
 * change log itself. `deps.openParent` is the one genuinely external port
 * (a sibling module's action) and is faked per test; `deps.onBodyChanged` is
 * a recorder. The cascade over a narrowed scope's descendants (§6.6) is out
 * of scope here — B6b.
 */
import { changes, documents, subscriptions } from "@hyperidle/db";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import type { DocumentView, EditDocumentInput, OpenDocumentInput } from "@hyperidle/domain-model";
import type { ObjectChangeEvent } from "@hyperidle/event-bus";
import { eq } from "drizzle-orm";
import type { Action } from "../action-types.js";
import { createDocumentActions, type DocumentActionsDeps } from "../document-actions.js";
import { insertDocument } from "../document-store.js";
import {
	actionFor,
	ctxFor,
	docValues,
	readChanges,
	readRow,
	realOpenParent,
	seedTask,
	seedTeam,
	seedThread,
	seedUser,
	writeDeps,
} from "./_helpers.js";

function editAction(deps: DocumentActionsDeps): Action<EditDocumentInput, DocumentView> {
	return actionFor<EditDocumentInput, DocumentView>(createDocumentActions(deps), "edit_document");
}

describe("edit_document — stale version", () => {
	test("two edits, the second carrying version 1, is refused and writes nothing", async ({
		db,
	}) => {
		await seedUser(db, "writer-stale-1");
		const edit = editAction(writeDeps());
		const ctx = ctxFor(db, "writer-stale-1");

		const created = await edit.run(ctx, {
			id: "doc-stale-1",
			title: "First title",
			body: "first body",
		});
		expect(created.ok).toBe(true);
		if (!created.ok) throw new Error("expected success");
		expect(created.data.document.version).toBe(1);

		const secondWriterWon = await edit.run(ctx, {
			id: "doc-stale-1",
			title: "Second writer's title",
			version: 1,
		});
		expect(secondWriterWon.ok).toBe(true);
		if (!secondWriterWon.ok) throw new Error("expected success");
		expect(secondWriterWon.data.document.version).toBe(2);

		const staleResult = await edit.run(ctx, {
			id: "doc-stale-1",
			title: "Stale writer's title",
			version: 1,
		});

		expect(staleResult.ok).toBe(false);
		if (staleResult.ok) throw new Error("expected a refusal");
		expect(staleResult.problems).toHaveLength(1);
		expect(staleResult.problems[0]?.code).toBe("stale");

		const row = await readRow(db, "doc-stale-1");
		expect(row?.title).toBe("Second writer's title");
		expect(row?.version).toBe(2);

		const changeRows = await readChanges(db, "doc-stale-1");
		expect(changeRows).toHaveLength(2); // created + the one successful edit, no third
	});
});

describe("edit_document — D-invariants (document parent/state checks)", () => {
	test("parent_not_found — a document parent that does not exist", async ({ db }) => {
		await seedUser(db, "writer-d2-doc-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-d2-doc-1"), {
			title: "Orphan",
			body: "x",
			parent: { kind: "document", id: "does-not-exist" },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("parent_not_found");
		const rows = await db.select().from(documents).where(eq(documents.title, "Orphan"));
		expect(rows).toHaveLength(0);
	});

	test("parent_not_found — a task parent that does not exist (deps.openParent)", async ({ db }) => {
		await seedUser(db, "writer-d2-task-1", { kind: "ai" });
		// `realOpenParent` really queries `tasks` via `ctx.db` — no row for
		// "nope", so a real empty-result SELECT decides `exists: false`, not a
		// canned stub. If `edit_document` ever again calls this from inside its
		// own open transaction, this query hangs on the same PGlite connection
		// instead of returning — the short timeout below is what turns that
		// hang into a failing test instead of a stuck run.
		const deps = writeDeps({ openParent: realOpenParent() });
		const result = await editAction(deps).run(ctxFor(db, "writer-d2-task-1"), {
			as: "artifact",
			title: "Output",
			body: "x",
			parent: { kind: "task", id: "nope" },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("parent_not_found");
	}, 5000);

	test("forbidden_parent_kind: a non-internal caller may not name a subscription parent", async ({
		db,
	}) => {
		await seedUser(db, "writer-d2-subscription-1", { kind: "ai" });
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-d2-subscription-1"), {
			as: "document",
			title: "Prompt body",
			body: "x",
			parent: { kind: "subscription", id: "no-such-subscription" },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("forbidden_parent_kind");
	});

	test("forbidden_parent_kind: a non-internal caller may not name an agent parent", async ({
		db,
	}) => {
		await seedUser(db, "writer-d2-agent-1", { kind: "ai" });
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-d2-agent-1"), {
			as: "document",
			title: "Identity body",
			body: "x",
			parent: { kind: "agent", id: "no-such-agent" },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("forbidden_parent_kind");
	});

	test("parent_not_found — a subscription parent that does not exist, on the internal path", async ({
		db,
	}) => {
		await seedUser(db, "writer-d2-subscription-2", { kind: "ai" });
		const deps = writeDeps({
			systemParentExists: async (_exec, _kind, _id) => false,
		});
		const result = await editAction(deps).run(
			ctxFor(db, "writer-d2-subscription-2", { internal: true }),
			{
				as: "document",
				title: "Prompt body",
				body: "x",
				parent: { kind: "subscription", id: "no-such-subscription" },
			},
		);
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("parent_not_found");
	});

	test("cycle — moving a root under its own grandchild is refused", async ({ db }) => {
		await seedUser(db, "writer-d3-1");
		const root = await insertDocument(db, docValues({ id: "d3-root", title: "Root" }));
		const child = await insertDocument(
			db,
			docValues({ id: "d3-child", title: "Child", parentKind: "document", parentId: root.id }),
		);
		await insertDocument(
			db,
			docValues({
				id: "d3-grandchild",
				title: "Grandchild",
				parentKind: "document",
				parentId: child.id,
			}),
		);

		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-d3-1"), {
			id: root.id,
			parent: { kind: "document", id: "d3-grandchild" },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("cycle");

		const row = await readRow(db, root.id);
		expect(row?.parentId).toBeNull();
	});

	// Moved from the deleted `knowledge-tree-invariants.integration.test.ts`
	// (B21) — D3's own re-check runs LIVE inside the write's transaction
	// (`document-actions.ts`'s `editDocumentRun`) precisely so two moves that
	// each look legal against the pre-race tree cannot together produce a
	// cycle no single read would catch.
	test("cycle — two concurrent reparents that are each individually legal against the pre-race tree must not both succeed", async ({
		db,
	}) => {
		await seedUser(db, "writer-d3-race");
		const x = await insertDocument(db, docValues({ id: "d3-race-x", title: "X" }));
		const y = await insertDocument(db, docValues({ id: "d3-race-y", title: "Y" }));

		const deps = writeDeps();
		const results = await Promise.allSettled([
			editAction(deps).run(ctxFor(db, "writer-d3-race"), {
				id: x.id,
				parent: { kind: "document", id: y.id },
			}),
			editAction(deps).run(ctxFor(db, "writer-d3-race"), {
				id: y.id,
				parent: { kind: "document", id: x.id },
			}),
		]);

		const succeeded = results.filter((r) => r.status === "fulfilled" && r.value.ok).length;
		expect(succeeded).toBeLessThanOrEqual(1);
	});

	test("depth_exceeded — a 32-deep chain refuses one more", async ({ db }) => {
		await seedUser(db, "writer-d4-1");
		let parentId: string | null = null;
		let deepestId = "";
		for (let depth = 1; depth <= 32; depth++) {
			const id = `d4-node-${depth}`;
			await insertDocument(
				db,
				docValues({
					id,
					title: id,
					parentKind: parentId ? "document" : null,
					parentId,
				}),
			);
			parentId = id;
			deepestId = id;
		}

		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-d4-1"), {
			title: "One too deep",
			body: "x",
			parent: { kind: "document", id: deepestId },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("depth_exceeded");
	});

	test("slot_taken — a second prompt on one subscription is refused, only reachable at create", async ({
		db,
	}) => {
		await seedUser(db, "writer-d5-1", { kind: "ai" });
		// A subscription parent is internal-only (`forbidden_parent_kind`); D5 itself
		// is about the slot, not the caller, so this simulates the subscriptions
		// route's own in-process binding rather than a client door.
		const edit = editAction(writeDeps({ systemParentExists: async () => true }));
		const ctx = ctxFor(db, "writer-d5-1", { internal: true });
		const first = await edit.run(ctx, {
			as: "document",
			title: "The prompt",
			body: "x",
			slot: "prompt",
			parent: { kind: "subscription", id: "subscription-d5-1" },
		});
		expect(first.ok).toBe(true);

		const second = await edit.run(ctx, {
			as: "document",
			title: "A second prompt",
			body: "y",
			slot: "prompt",
			parent: { kind: "subscription", id: "subscription-d5-1" },
		});
		expect(second.ok).toBe(false);
		if (second.ok) throw new Error("expected a refusal");
		expect(second.problems[0]?.code).toBe("slot_taken");
	});

	test("scope_too_wide — a factory-scoped child under a team-scoped parent is refused", async ({
		db,
	}) => {
		await seedTeam(db, "team-d6-1");
		await seedUser(db, "writer-d6-1", { teamId: "team-d6-1" });
		const parent = await insertDocument(
			db,
			docValues({ id: "d6-parent", title: "Team doc", scopeKind: "team", scopeId: "team-d6-1" }),
		);

		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-d6-1"), {
			title: "Too wide",
			body: "x",
			scopeKind: "factory",
			parent: { kind: "document", id: parent.id },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("scope_too_wide");
	});

	test("forbidden_parent — the named parent is another person's memory", async ({ db }) => {
		await seedUser(db, "writer-d8-owner");
		await seedUser(db, "writer-d8-other");
		const memory = await insertDocument(
			db,
			docValues({
				id: "d8-private-memory",
				title: "Private",
				scopeKind: "user",
				scopeId: "writer-d8-owner",
			}),
		);

		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-d8-other"), {
			title: "Sneaky child",
			body: "x",
			parent: { kind: "document", id: memory.id },
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("forbidden_parent");

		// the refused edit writes nothing
		const rows = await db.select().from(documents).where(eq(documents.title, "Sneaky child"));
		expect(rows).toHaveLength(0);
	});
});

describe("edit_document — the combined cases", () => {
	test("case 2 — moving a slotted document is refused by I10 before D5 is ever consulted", async ({
		db,
	}) => {
		await seedUser(db, "writer-case2-1", { kind: "ai" });
		// Internal, same reason as D5 above — a subscription parent is internal-only,
		// and this case is about I10 firing before D5, not about who may name
		// a subscription.
		const edit = editAction(writeDeps({ systemParentExists: async () => true }));
		const ctx = ctxFor(db, "writer-case2-1", { internal: true });
		const prompt = await edit.run(ctx, {
			as: "document",
			title: "The prompt",
			body: "x",
			slot: "prompt",
			parent: { kind: "subscription", id: "subscription-case2-1" },
		});
		expect(prompt.ok).toBe(true);
		if (!prompt.ok) throw new Error("expected success");

		const moved = await edit.run(ctx, {
			id: prompt.data.document.id,
			parent: { kind: "subscription", id: "subscription-case2-2" },
		});
		expect(moved.ok).toBe(false);
		if (moved.ok) throw new Error("expected a refusal");
		expect(moved.problems[0]?.code).toBe("slotted_document_cannot_move");
	});

	test("case 3 — an explicit thread parent wins over the calling task's stamp", async ({ db }) => {
		await seedUser(db, "writer-case3-1", { kind: "ai" });
		const deps = writeDeps({
			openParent: async (_ctx, kind, id) => {
				if (kind === "thread" && id === "thread-case3-1") return { exists: true, teamId: "t-3" };
				if (kind === "task" && id === "task-case3-1") return { exists: true, teamId: "t-task-3" };
				throw new Error(`unexpected openParent(${kind}, ${id})`);
			},
		});
		const ctx = ctxFor(db, "writer-case3-1", {
			caller: { sessionId: "s3", taskId: "task-case3-1", threadId: null },
		});

		const result = await editAction(deps).run(ctx, {
			as: "artifact",
			title: "Attached to the thread",
			body: "x",
			parent: { kind: "thread", id: "thread-case3-1" },
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.parentKind).toBe("thread");
		expect(result.data.document.parentId).toBe("thread-case3-1");
	});

	test("case 5 — memory + slot: the slot is silently forced to ordinary, no problem raised", async ({
		db,
	}) => {
		await seedUser(db, "writer-case5-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-case5-1"), {
			as: "memory",
			title: "My note",
			body: "x",
			slot: "skill",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.slot).toBe("ordinary");
	});

	test("case 6 — upsert-with-id + version: a version on a create is ignored, the row is created", async ({
		db,
	}) => {
		await seedUser(db, "writer-case6-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-case6-1"), {
			id: "brand-new",
			title: "New via id",
			body: "x",
			version: 3,
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.id).toBe("brand-new");
		expect(result.data.document.version).toBe(1);
	});

	test("case 7 — upsert-with-id + visibility: an invisible existing id answers not_found and creates nothing", async ({
		db,
	}) => {
		await seedUser(db, "case7-writer-a");
		await seedUser(db, "case7-writer-b");
		const a = await editAction(writeDeps()).run(ctxFor(db, "case7-writer-a"), {
			id: "m1",
			as: "memory",
			title: "A's private note",
			body: "x",
		});
		expect(a.ok).toBe(true);

		const b = await editAction(writeDeps()).run(ctxFor(db, "case7-writer-b"), {
			id: "m1",
			title: "B tries to overwrite",
		});
		expect(b.ok).toBe(false);
		if (b.ok) throw new Error("expected a refusal");
		expect(b.problems).toHaveLength(1);
		expect(b.problems[0]?.code).toBe("not_found");

		const row = await readRow(db, "m1");
		expect(row?.title).toBe("A's private note");
		const rows = await db.select().from(documents).where(eq(documents.id, "m1"));
		expect(rows).toHaveLength(1);
	});

	test("case 8 — an artifact cannot be private, and a teammate on a different team can read a shared-task artifact", async ({
		db,
	}) => {
		await seedUser(db, "writer-case8-1", { kind: "ai" });
		await seedUser(db, "case8-teammate", { kind: "human" });

		const refused = await editAction(writeDeps()).run(ctxFor(db, "writer-case8-1"), {
			as: "artifact",
			title: "Private artifact?",
			body: "x",
			scopeKind: "user",
			parent: { kind: "task", id: "task-case8-1" },
		});
		expect(refused.ok).toBe(false);
		if (refused.ok) throw new Error("expected a refusal");
		expect(refused.problems[0]?.code).toBe("artifact_cannot_be_private");

		const deps = writeDeps({
			openParent: async () => ({ exists: true, teamId: "team-case8-owner" }),
		});
		const created = await editAction(deps).run(ctxFor(db, "writer-case8-1"), {
			as: "artifact",
			title: "Shared output",
			body: "x",
			parent: { kind: "task", id: "task-case8-1" },
		});
		expect(created.ok).toBe(true);
		if (!created.ok) throw new Error("expected success");

		const openDoc = actionFor<OpenDocumentInput, DocumentView>(
			createDocumentActions(deps),
			"open_document",
		);
		const seen = await openDoc.run(ctxFor(db, "case8-teammate"), { id: created.data.document.id });
		expect(seen.ok).toBe(true);
	});
});

describe("edit_document — create", () => {
	test("no id — a new uuid is assigned", async ({ db }) => {
		await seedUser(db, "writer-create-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-create-1"), {
			title: "No id given",
			body: "x",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.id.length).toBeGreaterThan(0);
		const row = await readRow(db, result.data.document.id);
		expect(row?.title).toBe("No id given");
	});
});

describe("edit_document — `as` forcing", () => {
	test("as:'memory' forces private scope and is readable by the owner of the writing agent", async ({
		db,
	}) => {
		await seedUser(db, "memory-owner-1");
		await seedUser(db, "memory-agent-1", { kind: "ai", ownerUserId: "memory-owner-1" });

		const deps = writeDeps();
		const result = await editAction(deps).run(ctxFor(db, "memory-agent-1"), {
			as: "memory",
			title: "Agent's own note",
			body: "x",
			scopeKind: "team", // I3 would refuse this if it survived — it must never reach the row
			parent: null,
		});
		// I3/I4 refuse explicit scope/parent on a memory — this call is only
		// valid once those are absent; assert the refusal, then the real write.
		expect(result.ok).toBe(false);

		const ok = await editAction(deps).run(ctxFor(db, "memory-agent-1"), {
			as: "memory",
			title: "Agent's own note",
			body: "x",
		});
		expect(ok.ok).toBe(true);
		if (!ok.ok) throw new Error("expected success");
		expect(ok.data.document.scopeKind).toBe("user");
		expect(ok.data.document.scopeId).toBe("memory-agent-1");
		expect(ok.data.document.parentKind).toBeNull();
		expect(ok.data.document.as).toBe("memory");

		const openDoc = actionFor<OpenDocumentInput, DocumentView>(
			createDocumentActions(deps),
			"open_document",
		);
		const seenByOwner = await openDoc.run(ctxFor(db, "memory-owner-1"), {
			id: ok.data.document.id,
		});
		expect(seenByOwner.ok).toBe(true);
	});

	test("as:'artifact' from an agent in a task session gets the task stamped", async ({ db }) => {
		await seedUser(db, "artifact-agent-1", { kind: "ai" });
		await seedTeam(db, "team-artifact-1");
		await seedThread(db, "thread-artifact-1", {
			hostId: "team-artifact-1",
			initiatorId: "artifact-agent-1",
		});
		await seedTask(db, "task-artifact-1", {
			teamId: "team-artifact-1",
			threadId: "thread-artifact-1",
		});
		// `realOpenParent` really queries `tasks` via `ctx.db` for the stamped
		// parent's existence and team — see its own doc comment for why a
		// canned stub here would miss the hang this suite guards against.
		const deps = writeDeps({ openParent: realOpenParent() });
		const ctx = ctxFor(db, "artifact-agent-1", {
			caller: { sessionId: "s1", taskId: "task-artifact-1", threadId: null },
		});

		const result = await editAction(deps).run(ctx, {
			as: "artifact",
			title: "Tool output",
			body: "the result",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.parentKind).toBe("task");
		expect(result.data.document.parentId).toBe("task-artifact-1");
		// same call proves the task-team fallback arm of A4, since the agent
		// has no team of its own here.
		expect(result.data.document.scopeKind).toBe("team");
		expect(result.data.document.scopeId).toBe("team-artifact-1");
	}, 5000);

	test("as:'document' with no scope — the actor's own team wins, the task fallback is never consulted", async ({
		db,
	}) => {
		await seedTeam(db, "team-direct-1");
		await seedUser(db, "document-agent-1", { kind: "ai", teamId: "team-direct-1" });
		let openParentCalls = 0;
		const deps = writeDeps({
			openParent: async () => {
				openParentCalls++;
				return { exists: true, teamId: "should-never-be-used" };
			},
		});

		const result = await editAction(deps).run(ctxFor(db, "document-agent-1"), {
			as: "document",
			title: "Team doc",
			body: "x",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.scopeKind).toBe("team");
		expect(result.data.document.scopeId).toBe("team-direct-1");
		expect(openParentCalls).toBe(0);
	});

	test("as:'document' with no scope and no team — falls all the way to factory", async ({ db }) => {
		await seedUser(db, "document-human-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "document-human-1"), {
			as: "document",
			title: "Factory doc",
			body: "x",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.scopeKind).toBe("factory");
		expect(result.data.document.scopeId).toBeNull();
	});
});

describe("edit_document — the `changes` row", () => {
	test("create appends exactly one 'created' row with a null before and the full after", async ({
		db,
	}) => {
		await seedUser(db, "writer-changes-create-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-changes-create-1"), {
			id: "doc-changes-create-1",
			title: "New doc",
			body: "hello",
		});
		expect(result.ok).toBe(true);

		const rows = await readChanges(db, "doc-changes-create-1");
		expect(rows).toHaveLength(1);
		expect(rows[0]?.kind).toBe("created");
		expect(rows[0]?.before).toBeNull();
		const after = JSON.parse(rows[0]?.after ?? "{}");
		expect(after.id).toBe("doc-changes-create-1");
		expect(after.title).toBe("New doc");
		expect(after.body).toBe("hello");
	});

	test("edit appends exactly one 'changed' row naming only the fields that differ, plus id", async ({
		db,
	}) => {
		await seedUser(db, "writer-changes-edit-1");
		const edit = editAction(writeDeps());
		const ctx = ctxFor(db, "writer-changes-edit-1");
		await edit.run(ctx, { id: "doc-changes-edit-1", title: "Before", body: "same body" });

		const result = await edit.run(ctx, { id: "doc-changes-edit-1", title: "After" });
		expect(result.ok).toBe(true);

		const rows = await readChanges(db, "doc-changes-edit-1");
		expect(rows).toHaveLength(2);
		const changedRow = rows.find((r) => r.kind === "changed");
		expect(changedRow).toBeDefined();
		const before = JSON.parse(changedRow?.before ?? "{}");
		const after = JSON.parse(changedRow?.after ?? "{}");
		expect(before).toEqual({ id: "doc-changes-edit-1", title: "Before" });
		expect(after).toEqual({ id: "doc-changes-edit-1", title: "After" });
	});

	test("a refused edit appends no `changes` row", async ({ db }) => {
		await seedUser(db, "writer-changes-refused-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-changes-refused-1"), {
			title: "  ",
		});
		expect(result.ok).toBe(false);
		const rows = await db.select().from(changes).where(eq(changes.object, "document"));
		expect(rows).toHaveLength(0);
	});
});

describe("edit_document — onBodyChanged fires on a body change", () => {
	test("called once on create, and again only when body actually changes — not on a title-only edit", async ({
		db,
	}) => {
		await seedUser(db, "writer-body-1");
		const calls: string[] = [];
		const deps = writeDeps({
			onBodyChanged: async (_exec, documentId) => {
				calls.push(documentId);
			},
		});
		const edit = editAction(deps);
		const ctx = ctxFor(db, "writer-body-1");

		const created = await edit.run(ctx, {
			id: "doc-body-1",
			title: "T1",
			body: "original body",
		});
		expect(created.ok).toBe(true);
		expect(calls).toEqual(["doc-body-1"]);

		const titleOnly = await edit.run(ctx, { id: "doc-body-1", title: "T2" });
		expect(titleOnly.ok).toBe(true);
		expect(calls).toEqual(["doc-body-1"]); // unchanged

		const repeatedTitle = await edit.run(ctx, {
			id: "doc-body-1",
			body: "# T2\n\noriginal body",
		});
		expect(repeatedTitle.ok).toBe(true);
		expect(calls).toEqual(["doc-body-1"]);

		const bodyEdit = await edit.run(ctx, { id: "doc-body-1", body: "new body" });
		expect(bodyEdit.ok).toBe(true);
		expect(calls).toEqual(["doc-body-1", "doc-body-1"]);
	});
});

describe("edit_document — usage columns", () => {
	test("editing does not bump readCount, and the four usage fields are never writable", async ({
		db,
	}) => {
		await seedUser(db, "writer-usage-1");
		const deps = writeDeps();
		const edit = editAction(deps);
		const ctx = ctxFor(db, "writer-usage-1");

		const created = await edit.run(ctx, { id: "doc-usage-1", title: "T1", body: "B1" });
		expect(created.ok).toBe(true);

		const openDoc = actionFor<OpenDocumentInput, DocumentView>(
			createDocumentActions(deps),
			"open_document",
		);
		const opened = await openDoc.run(ctx, { id: "doc-usage-1" });
		expect(opened.ok).toBe(true);
		if (!opened.ok) throw new Error("expected success");
		expect(opened.data.document.readCount).toBe(1);

		const edited = await edit.run(ctx, { id: "doc-usage-1", title: "T2" });
		expect(edited.ok).toBe(true);
		if (!edited.ok) throw new Error("expected success");
		expect(edited.data.document.readCount).toBe(1); // unaffected by the edit
		expect(edited.data.document.lastReadAt).not.toBeNull();
		expect(edited.data.document.sessionUseCount).toBe(0);
		expect(edited.data.document.lastUsedAt).toBeNull();

		const row = await readRow(db, "doc-usage-1");
		expect(row?.readCount).toBe(1);
		expect(row?.sessionUseCount).toBe(0);
		expect(row?.lastUsedAt).toBeNull();
	});
});

describe("edit_document — status archive/restore", () => {
	test("archive, then a further edit is refused until restored", async ({ db }) => {
		await seedUser(db, "writer-status-1");
		const edit = editAction(writeDeps());
		const ctx = ctxFor(db, "writer-status-1");

		await edit.run(ctx, { id: "doc-status-1", title: "T1", body: "B1", status: "active" });

		const archived = await edit.run(ctx, { id: "doc-status-1", status: "archived" });
		expect(archived.ok).toBe(true);
		if (!archived.ok) throw new Error("expected success");
		expect(archived.data.document.status).toBe("archived");

		const blocked = await edit.run(ctx, { id: "doc-status-1", title: "Sneaky while archived" });
		expect(blocked.ok).toBe(false);
		if (blocked.ok) throw new Error("expected a refusal");
		expect(blocked.problems[0]?.code).toBe("status_from_archived");

		const restored = await edit.run(ctx, { id: "doc-status-1", status: "active" });
		expect(restored.ok).toBe(true);
		if (!restored.ok) throw new Error("expected success");
		expect(restored.data.document.status).toBe("active");

		const afterRestore = await edit.run(ctx, { id: "doc-status-1", title: "Now allowed" });
		expect(afterRestore.ok).toBe(true);
		if (!afterRestore.ok) throw new Error("expected success");
		expect(afterRestore.data.document.title).toBe("Now allowed");
	});
});

describe("edit_document — the post-commit push", () => {
	test("pushes on document:<id> with the real before/after and on documents with both redacted to null", async ({
		db,
	}) => {
		await seedUser(db, "writer-push-1");
		const pushed: { topic: string; envelope: unknown }[] = [];
		const deps = writeDeps({
			wsPush: (topic, envelope) => {
				pushed.push({ topic, envelope });
			},
		});

		const result = await editAction(deps).run(ctxFor(db, "writer-push-1"), {
			id: "doc-push-1",
			title: "Pushed",
			body: "x",
		});
		expect(result.ok).toBe(true);

		expect(pushed).toHaveLength(2);
		const docTopic = pushed.find((p) => p.topic === "document:doc-push-1");
		const globalTopic = pushed.find((p) => p.topic === "documents");
		expect(docTopic).toBeDefined();
		expect(globalTopic).toBeDefined();

		const docEnvelope = docTopic?.envelope as { kind: string; data: Record<string, unknown> };
		expect(docEnvelope.kind).toBe("document.created");
		expect(docEnvelope.data.after).toMatchObject({ title: "Pushed" });

		const globalEnvelope = globalTopic?.envelope as { kind: string; data: Record<string, unknown> };
		expect(globalEnvelope.kind).toBe("document.created");
		expect(globalEnvelope.data.before).toBeNull();
		expect(globalEnvelope.data.after).toBeNull();
	});

	test("no wsPush configured — the edit still succeeds", async ({ db }) => {
		await seedUser(db, "writer-push-2");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-push-2"), {
			title: "No push configured",
			body: "x",
		});
		expect(result.ok).toBe(true);
	});
});

describe("edit_document — object events, one per changes row post commit", () => {
	test("create emits exactly one document.created carrying the row", async ({ db }) => {
		await seedUser(db, "writer-event-1");
		const ctx = ctxFor(db, "writer-event-1");
		const events: ObjectChangeEvent[] = [];
		ctx.eventBus.on("document.created", (e) => events.push(e));

		const result = await editAction(writeDeps()).run(ctx, {
			id: "doc-event-1",
			title: "New doc",
			body: "hello",
		});
		expect(result.ok).toBe(true);

		expect(events).toHaveLength(1);
		expect(events[0]?.change.objectId).toBe("doc-event-1");
		expect(events[0]?.change.before).toBeNull();
		expect(events[0]?.change.after).toMatchObject({ title: "New doc" });
		expect(events[0]?.cascade).toBeUndefined();
	});

	test("an edit emits exactly one document.changed naming only the fields that differ", async ({
		db,
	}) => {
		await seedUser(db, "writer-event-2");
		const edit = editAction(writeDeps());
		const ctx = ctxFor(db, "writer-event-2");
		await edit.run(ctx, { id: "doc-event-2", title: "Before", body: "same body" });

		const events: ObjectChangeEvent[] = [];
		ctx.eventBus.on("document.changed", (e) => events.push(e));

		const result = await edit.run(ctx, { id: "doc-event-2", title: "After" });
		expect(result.ok).toBe(true);

		expect(events).toHaveLength(1);
		expect(events[0]?.change.objectId).toBe("doc-event-2");
		expect(events[0]?.change.before).toEqual({ id: "doc-event-2", title: "Before" });
		expect(events[0]?.change.after).toEqual({ id: "doc-event-2", title: "After" });
	});

	test("a scope-narrowing cascade emits one document.changed per narrowed child, alongside the parent's own", async ({
		db,
	}) => {
		await seedUser(db, "writer-event-3");
		const edit = editAction(writeDeps());
		const ctx = ctxFor(db, "writer-event-3");

		const parent = await edit.run(ctx, {
			id: "doc-event-parent",
			title: "Parent",
			body: "p",
			scopeKind: "factory",
		});
		expect(parent.ok).toBe(true);
		const child = await edit.run(ctx, {
			id: "doc-event-child",
			title: "Child",
			body: "c",
			parent: { kind: "document", id: "doc-event-parent" },
		});
		expect(child.ok).toBe(true);

		const events: ObjectChangeEvent[] = [];
		ctx.eventBus.on("document.changed", (e) => events.push(e));

		const narrowed = await edit.run(ctx, {
			id: "doc-event-parent",
			scopeKind: "team",
			scopeId: "team-event-1",
		});
		expect(narrowed.ok).toBe(true);

		const parentEvent = events.find((e) => e.change.objectId === "doc-event-parent");
		const childEvent = events.find((e) => e.change.objectId === "doc-event-child");
		expect(parentEvent).toBeDefined();
		expect(childEvent).toBeDefined();
	});
});

describe("edit_document — never a read", () => {
	test("an edit returns through assembleDocumentView, not open_document.run — readCount stays 0 through the edit itself", async ({
		db,
	}) => {
		await seedUser(db, "writer-never-read-1");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-never-read-1"), {
			title: "Never a read",
			body: "x",
		});
		expect(result.ok).toBe(true);
		if (!result.ok) throw new Error("expected success");
		expect(result.data.document.readCount).toBe(0);
		const row = await readRow(db, result.data.document.id);
		expect(row?.readCount).toBe(0);
	});
});

describe("edit_document — a user-scoped write with no scopeId defaults to the actor (readability fix)", () => {
	test("scopeKind:'user' with no scopeId stores the actor as scopeId, so the writer can open it and a stranger gets not_found", async ({
		db,
	}) => {
		await seedUser(db, "writer-scope-default");
		await seedUser(db, "stranger-scope-default");
		const deps = writeDeps();
		const openAction = (d: DocumentActionsDeps) =>
			actionFor<OpenDocumentInput, DocumentView>(createDocumentActions(d), "open_document");

		const created = await editAction(deps).run(ctxFor(db, "writer-scope-default"), {
			as: "document",
			title: "User-scoped, no id given",
			body: "x",
			scopeKind: "user",
		});
		expect(created.ok).toBe(true);
		if (!created.ok) throw new Error("expected success");
		expect(created.data.document.scopeKind).toBe("user");
		expect(created.data.document.scopeId).toBe("writer-scope-default");

		const row = await readRow(db, created.data.document.id);
		expect(row?.scopeId).toBe("writer-scope-default");

		const seenByWriter = await openAction(deps).run(ctxFor(db, "writer-scope-default"), {
			id: created.data.document.id,
		});
		expect(seenByWriter.ok).toBe(true);

		const seenByStranger = await openAction(deps).run(ctxFor(db, "stranger-scope-default"), {
			id: created.data.document.id,
		});
		expect(seenByStranger.ok).toBe(false);
		if (seenByStranger.ok) throw new Error("expected a refusal");
		expect(seenByStranger.problems[0]?.code).toBe("not_found");
	});
});

describe("edit_document — discipline is explicit only", () => {
	test("a child document does not inherit its parent's discipline", async ({ db }) => {
		await seedUser(db, "writer-discipline-1");
		const deps = writeDeps();
		const edit = editAction(deps);
		const ctx = ctxFor(db, "writer-discipline-1");

		const parent = await edit.run(ctx, {
			title: "Design practice",
			body: "x",
			discipline: "design",
		});
		expect(parent.ok).toBe(true);
		if (!parent.ok) throw new Error("expected success");
		expect(parent.data.document.discipline).toBe("design");

		const child = await edit.run(ctx, {
			title: "Child doc",
			body: "y",
			parent: { kind: "document", id: parent.data.document.id },
		});
		expect(child.ok).toBe(true);
		if (!child.ok) throw new Error("expected success");
		expect(child.data.document.discipline).toBeNull();
	});

	test("an edit that omits discipline leaves it unchanged; an explicit null clears it", async ({
		db,
	}) => {
		await seedUser(db, "writer-discipline-2");
		const deps = writeDeps();
		const edit = editAction(deps);
		const ctx = ctxFor(db, "writer-discipline-2");

		const created = await edit.run(ctx, { title: "Doc", body: "x", discipline: "builder" });
		expect(created.ok).toBe(true);
		if (!created.ok) throw new Error("expected success");

		const untouched = await edit.run(ctx, {
			id: created.data.document.id,
			version: created.data.document.version,
			body: "y",
		});
		expect(untouched.ok).toBe(true);
		if (!untouched.ok) throw new Error("expected success");
		expect(untouched.data.document.discipline).toBe("builder");

		const cleared = await edit.run(ctx, {
			id: created.data.document.id,
			version: untouched.data.document.version,
			discipline: null,
		});
		expect(cleared.ok).toBe(true);
		if (!cleared.ok) throw new Error("expected success");
		expect(cleared.data.document.discipline).toBeNull();
	});
});

describe("edit_document — an agent_file must be bound to its agent", () => {
	test("no parent is refused with a real Problem, not a raw constraint violation", async ({
		db,
	}) => {
		await seedUser(db, "writer-af-1");
		const deps = writeDeps();
		const edit = editAction(deps);

		const result = await edit.run(ctxFor(db, "writer-af-1", { internal: true }), {
			title: "Orphan identity",
			body: "x",
			slot: "agent_file",
		});
		expect(result.ok).toBe(false);
		if (result.ok) throw new Error("expected a refusal");
		expect(result.problems[0]?.code).toBe("agent_file_needs_agent_parent");
	});

	test("bound to its agent succeeds", async ({ db }) => {
		await seedUser(db, "writer-af-2");
		const deps = writeDeps({ systemParentExists: async () => true });
		const edit = editAction(deps);

		const result = await edit.run(ctxFor(db, "writer-af-2", { internal: true }), {
			title: "Bound identity",
			body: "x",
			slot: "agent_file",
			parent: { kind: "agent", id: "agent-af-2" },
		});
		expect(result.ok).toBe(true);
	});
});

describe("edit_document — the icon, and who follows", () => {
	test("an icon is set and read back, then cleared; each change is recorded", async ({ db }) => {
		await seedUser(db, "writer-icon-1");
		const edit = editAction(writeDeps());
		const ctx = ctxFor(db, "writer-icon-1");
		await edit.run(ctx, { id: "doc-icon-1", title: "Trials", body: "" });

		const set = await edit.run(ctx, { id: "doc-icon-1", icon: "⏳" });
		const cleared = await edit.run(ctx, { id: "doc-icon-1", icon: null });

		expect(set.ok && set.data.document.icon).toBe("⏳");
		expect(cleared.ok && cleared.data.document.icon).toBeNull();
		const rows = await readChanges(db, "doc-icon-1");
		expect(rows.map((r) => JSON.parse(r.after ?? "{}").icon)).toEqual([null, "⏳", null]);
	});

	test("a document says how many others follow it", async ({ db }) => {
		for (const id of ["reader-f-1", "follower-f-1", "follower-f-2", "other-f-1"])
			await seedUser(db, id);
		await db.insert(documents).values(
			docValues({
				id: "doc-f-1",
				title: "Deploy rule",
				body: "",
				format: "markdown",
				status: "active",
				updatedBy: "reader-f-1",
			}),
		);
		const follow = (userId: string, objectId: string) => ({
			id: `sub-${userId}-${objectId}`,
			userId,
			event: "document.changed",
			objectId,
			createdAt: "2026-01-01T00:00:00.000Z",
			updatedAt: "2026-01-01T00:00:00.000Z",
		});
		await db
			.insert(subscriptions)
			.values([
				follow("follower-f-1", "doc-f-1"),
				follow("follower-f-2", "doc-f-1"),
				follow("reader-f-1", "doc-f-1"),
				follow("other-f-1", "doc-other"),
			]);
		const open = actionFor<OpenDocumentInput, DocumentView>(
			createDocumentActions(writeDeps()),
			"open_document",
		);

		const view = await open.run(ctxFor(db, "reader-f-1"), { id: "doc-f-1" });

		expect(view.ok && view.data.followers).toBe(2);
	});
});

describe("edit_document — leading title heading stripped from body", () => {
	test.for([
		["matching ATX H1", "# How we onboard\n\nBody text", "Body text"],
		["ATX H1 with CRLF", "# How we onboard\r\n\r\nBody text", "Body text"],
		["ATX H1 with closing hashes", "# How we onboard ##\n\nBody text", "Body text"],
		[
			"different-case H1 not stripped",
			"# HOW WE ONBOARD\n\nBody text",
			"# HOW WE ONBOARD\n\nBody text",
		],
		[
			"setext H1 with leading blank line",
			"\nHow we onboard\n==============\n\nBody text",
			"Body text",
		],
		["heading-only body", "# How we onboard", ""],
		["different H1 kept", "# Introduction\n\nBody text", "# Introduction\n\nBody text"],
		["H2 not stripped", "## How we onboard", "## How we onboard"],
		["H1 not at document start", "Body text\n\n# How we onboard", "Body text\n\n# How we onboard"],
		["indented line not treated as H1", "    # How we onboard", "    # How we onboard"],
	] as const)("stores the expected body for %s", async ([_label, body, expected], { db }) => {
		const title = "How we onboard";
		await seedUser(db, "writer-strip");
		const result = await editAction(writeDeps()).run(ctxFor(db, "writer-strip"), {
			id: "doc-strip",
			title,
			body,
		});

		expect(result.ok && result.data.document.title).toBe(title);
		expect(await readRow(db, "doc-strip")).toMatchObject({ title, body: expected });
	});

	test("body starting with an H1 equal to the title on an edit is stripped", async ({ db }) => {
		await seedUser(db, "writer-strip-3");
		const edit = editAction(writeDeps());
		const ctx = ctxFor(db, "writer-strip-3");

		const created = await edit.run(ctx, {
			id: "doc-strip-3",
			title: "Deploy rule",
			body: "Details here",
		});
		expect(created.ok).toBe(true);
		if (!created.ok) throw new Error("expected success");

		const updated = await edit.run(ctx, {
			id: "doc-strip-3",
			body: "# Deploy rule\n\nRevised details",
		});

		expect(updated.ok && updated.data.document.body).toBe("Revised details");
	});

	test("renaming a document to match its leading H1 changes the stored body", async ({ db }) => {
		await seedUser(db, "writer-strip-rename");
		const calls: string[] = [];
		const edit = editAction(
			writeDeps({
				onBodyChanged: async (_exec, documentId) => {
					calls.push(documentId);
				},
			}),
		);
		const ctx = ctxFor(db, "writer-strip-rename");
		const id = "doc-strip-rename";
		const created = await edit.run(ctx, { id, title: "Old title", body: "# New title\n\nDetails" });
		expect(created.ok).toBe(true);

		const updated = await edit.run(ctx, { id, title: "New title" });
		expect(updated.ok && updated.data.document.body).toBe("Details");
		expect(calls).toEqual([id, id]);
	});
});
