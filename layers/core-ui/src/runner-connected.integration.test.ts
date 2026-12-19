import { threads, users } from "@hyperidle/db";
import type { ActionResult, ThreadView, UserRow } from "@hyperidle/domain-model";
import {
	createServiceTestApp,
	describe,
	expect,
	test,
} from "../../core-api/src/__testing__/test-fixtures.js";
import { disposeApp } from "../../core-api/src/app.js";
import { WsConnectionHub } from "../../core-api/src/ws-connection-hub.js";
import { peopleOf, threadWaitingText } from "./Thread.js";

describe("@claude runner banner", () => {
	test.for([
		{
			name: "the owner's runner",
			ownerRunner: true,
			browser: false,
			otherRunner: false,
			warning: "",
		},
		{
			name: "no connection",
			ownerRunner: false,
			browser: false,
			otherRunner: false,
			warning: " — No runner is connected. Open the HyperIdle app to let it reply.",
		},
		{
			name: "only the owner's browser and another person's runner",
			ownerRunner: false,
			browser: true,
			otherRunner: true,
			warning: " — No runner is connected. Open the HyperIdle app to let it reply.",
		},
	])(
		"shows the correct warning with $name",
		async ({ ownerRunner, browser, otherRunner, warning }, { db, eventBus, asPerson }) => {
			const owner = "person-alice";
			const now = new Date().toISOString();
			await db.insert(users).values({
				id: owner,
				name: "Alice",
				kind: "human",
				role: "member",
				status: "active",
				createdAt: now,
			});
			await db.insert(threads).values({
				id: "claude-thread",
				hostKind: "user",
				hostId: owner,
				initiatorId: owner,
				participants: JSON.stringify([owner]),
				createdAt: now,
				lastActiveAt: now,
			});
			const hub = new WsConnectionHub();
			if (ownerRunner) hub.addClient({ send() {} }, owner, true);
			if (browser) hub.addClient({ send() {} }, owner);
			if (otherRunner) hub.addClient({ send() {} }, "person-bob", true);

			const { app } = await createServiceTestApp(db, eventBus, undefined, hub);
			try {
				await asPerson(owner, app);
				const post = (action: string, input: Record<string, unknown>) =>
					app.request(`/api/actions/${action}`, {
						method: "POST",
						headers: { "Content-Type": "application/json" },
						body: JSON.stringify(input),
					});
				const sent = await post("send_message", {
					threadId: "claude-thread",
					text: "@claude look",
				});
				expect(sent.status, await sent.clone().text()).toBe(200);
				const opened = await post("open_thread", { id: "claude-thread" });
				const listed = await post("search_users", { runs: true });
				const thread = (await opened.json()) as ActionResult<ThreadView>;
				const people = (await listed.json()) as ActionResult<UserRow[]>;
				if (!(thread.ok && people.ok)) throw new Error(JSON.stringify({ thread, people }));
				expect(threadWaitingText([...thread.data.messages].reverse(), peopleOf(people.data))).toBe(
					`Waiting for Claude to respond${warning}`,
				);
			} finally {
				disposeApp(app);
			}
		},
	);
});
