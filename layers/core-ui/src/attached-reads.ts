import type { Message, ReviewPayload, TaskNode } from "@hyperidle/domain-model";
import type { call } from "./api";
import type { Inbox } from "./sidebar-lists";
import { onePerAsk } from "./task-page";

export interface Ask {
	readonly task: string;
	readonly message: Message;
}

/** A review hangs on the task it names; one that names none hangs on its thread's task. */
function reviewIsFor(m: Message, taskId: string): boolean {
	return m.type === "review" && ((m.payload as ReviewPayload).taskId ?? taskId) === taskId;
}

export async function readAsks(
	needy: readonly Pick<TaskNode, "id" | "threadId">[],
	openThread: (id: string) => Promise<readonly Message[]>,
): Promise<Ask[]> {
	const requests = new Map<string, Promise<readonly Message[]>>();
	const open = await Promise.all(
		needy.map(async (node) => {
			const request = requests.get(node.threadId) ?? openThread(node.threadId);
			requests.set(node.threadId, request);
			const messages = await request;
			return messages
				.filter(
					(m) =>
						m.resolvedAt === null &&
						m.deletedAt === null &&
						(m.type === "questionnaire" || reviewIsFor(m, node.id)),
				)
				.map((message) => ({ task: node.id, message }));
		}),
	);
	return onePerAsk(open.flat());
}

type NotificationIds = [tasks: string[], docs: string[], threads: string[]];

export function notificationKey(
	inbox: readonly { change: Pick<Inbox[number]["change"], "object" | "objectId"> }[],
): string {
	const about = (object: string) =>
		[
			...new Set(inbox.filter((r) => r.change.object === object).map((r) => r.change.objectId)),
		].sort();
	return JSON.stringify([about("task"), about("document"), about("thread")]);
}

export function readNotificationTitles(
	key: string,
	load: (ids: NotificationIds) => Promise<ReadonlyMap<string, string>>,
	publish: (titles: ReadonlyMap<string, string>) => void,
): (() => void) | undefined {
	const ids = JSON.parse(key) as NotificationIds;
	if (ids.every((group) => group.length === 0)) {
		publish(new Map());
		return;
	}
	let current = true;
	void load(ids).then((titles) => {
		if (current) publish(titles);
	});
	return () => {
		current = false;
	};
}

export async function loadNotificationTitles(
	[tasks, docs, threads]: NotificationIds,
	run: typeof call,
): Promise<ReadonlyMap<string, string>> {
	const [t, d, th] = await Promise.all([
		tasks.length ? run("search_tasks", { ids: tasks }) : null,
		docs.length ? run("search_documents", { ids: docs }) : null,
		threads.length ? run("search_threads", { ids: threads }) : null,
	]);
	return new Map([
		...(t?.ok ? t.data.map((x): [string, string] => [x.id, x.title]) : []),
		...(d?.ok ? d.data.map((x): [string, string] => [x.id, x.title]) : []),
		...(th?.ok ? th.data.map((x): [string, string] => [x.id, x.computedTitle]) : []),
	]);
}
