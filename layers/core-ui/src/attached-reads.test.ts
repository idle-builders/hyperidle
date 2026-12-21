import type { Message } from "@hyperidle/domain-model";
import { expect, test } from "vitest";
import type { call } from "./api";
import {
	loadNotificationTitles,
	notificationKey,
	readAsks,
	readNotificationTitles,
} from "./attached-reads";

function message(id: string, update: Partial<Message> = {}): Message {
	return {
		id,
		threadId: "shared",
		senderId: "person",
		type: "questionnaire",
		payload: {},
		clientKey: id,
		resolvedAt: null,
		deletedAt: null,
		redactedAt: null,
		createdAt: "2026-12-21T00:00:00Z",
		...update,
	};
}

test("reads each thread once per view and places asks in task order", async () => {
	const calls: string[] = [];
	const openThread = async (id: string) => {
		calls.push(id);
		return id === "shared"
			? [
					message("unnamed"),
					message("named", { payload: { taskId: "child" } }),
					message("unnamed-review", { type: "review", payload: {} }),
					message("other-review", { type: "review", payload: { taskId: "elsewhere" } }),
					message("review", { type: "review", payload: { taskId: "child" } }),
					message("deleted", { deletedAt: "now" }),
					message("resolved", { resolvedAt: "now" }),
				]
			: id === "other"
				? [message("later-task", { threadId: "other" })]
				: [];
	};
	const needy = [
		{ id: "parent", threadId: "shared" },
		{ id: "denied", threadId: "denied" },
		{ id: "child", threadId: "shared" },
		{ id: "sibling", threadId: "other" },
	];
	for (let view = 0; view < 2; view++) {
		const asks = await readAsks(needy, openThread);
		expect(asks.map(({ task, message }) => [task, message.id])).toEqual([
			["parent", "unnamed"],
			["child", "named"],
			["parent", "unnamed-review"],
			["child", "review"],
			["sibling", "later-task"],
		]);
	}
	expect(calls).toEqual(["shared", "denied", "other", "shared", "denied", "other"]);
	expect(await readAsks([], openThread)).toEqual([]);
	expect(calls).toHaveLength(6);
});

test("readAsks preserves needy task order when thread responses settle out of order", async () => {
	let resolveFirst!: (msgs: readonly Message[]) => void;
	const first = new Promise<readonly Message[]>((r) => {
		resolveFirst = r;
	});
	const pending = readAsks(
		[
			{ id: "slow-task", threadId: "slow" },
			{ id: "fast-task", threadId: "fast" },
		],
		(id) => (id === "slow" ? first : Promise.resolve([message("fast-q", { threadId: "fast" })])),
	);
	resolveFirst([message("slow-q", { threadId: "slow" })]);
	const asks = await pending;
	expect(asks.map(({ task, message }) => [task, message.id])).toEqual([
		["slow-task", "slow-q"],
		["fast-task", "fast-q"],
	]);
});

test("notification lookup keys ignore inbox order and repeated IDs", () => {
	const first = { change: { object: "task", objectId: "b" } } as const;
	const changes = [
		first,
		{ change: { object: "task", objectId: "a" } },
		{ change: { object: "document", objectId: "x" } },
	] as const;
	expect(notificationKey([...changes, first])).toBe(notificationKey([...changes].reverse()));
});

function deferredTitles() {
	let resolve!: (titles: ReadonlyMap<string, string>) => void;
	const promise = new Promise<ReadonlyMap<string, string>>((complete) => {
		resolve = complete;
	});
	return { promise, resolve };
}

test("notifications discard a title lookup completed after effect cleanup", async () => {
	const older = deferredTitles();
	const newer = deferredTitles();
	const seen: string[][] = [];
	const publish = (titles: ReadonlyMap<string, string>) => seen.push([...titles.keys()]);
	const cleanup = readNotificationTitles('[["old"],[],[]]', () => older.promise, publish);
	cleanup?.();
	readNotificationTitles('[["new"],[],[]]', () => newer.promise, publish);
	newer.resolve(new Map([["new", "New"]]));
	await newer.promise;
	older.resolve(new Map([["old", "Old"]]));
	await older.promise;
	expect(seen).toEqual([["new"]]);
});

test("empty notifications clear titles immediately without starting a lookup or letting an older lookup overwrite", async () => {
	const older = deferredTitles();
	const seen: string[][] = [];
	const publish = (titles: ReadonlyMap<string, string>) => seen.push([...titles.keys()]);
	const cleanup = readNotificationTitles('[["old"],[],[]]', () => older.promise, publish);
	cleanup?.();
	readNotificationTitles(
		notificationKey([]),
		() => {
			throw new Error("Unexpected title lookup");
		},
		publish,
	);
	older.resolve(new Map([["old", "Old"]]));
	await older.promise;
	expect(seen).toEqual([[]]);
});

test("loadNotificationTitles skips empty categories and keeps successful titles when one fails", async () => {
	const called: string[] = [];
	const run = (async (name: string) => {
		called.push(name);
		if (name === "search_tasks") return { ok: true, data: [{ id: "t1", title: "Ship it" }] };
		if (name === "search_threads")
			return { ok: false, problems: [{ code: "err", message: "denied" }] };
		throw new Error(`Unexpected call: ${name}`);
	}) as unknown as typeof call;
	const titles = await loadNotificationTitles([["t1"], [], ["th1"]], run);
	expect(called).toEqual(["search_tasks", "search_threads"]);
	expect([...titles.entries()]).toEqual([["t1", "Ship it"]]);
});
