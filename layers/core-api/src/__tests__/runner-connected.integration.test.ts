/**
 * Runner-connected banner: runnerConnected on a run-row reflects the owner's runner,
 * not the run-row's own (non-existent) socket or any browser connection.
 */
import { threads, users } from "@hyperidle/db";
import type { ActionResult, UserRow } from "@hyperidle/domain-model";
import { createServiceTestApp, describe, expect, test } from "../__testing__/test-fixtures.js";
import { disposeApp } from "../app.js";
import { WsConnectionHub } from "../ws-connection-hub.js";

describe("@claude runner banner — runnerConnected on run-row", () => {
	test.for([
		{
			name: "owner's runner connected",
			ownerRunner: true,
			browser: false,
			otherRunner: false,
			expected: true,
		},
		{
			name: "no connection",
			ownerRunner: false,
			browser: false,
			otherRunner: false,
			expected: false,
		},
		{
			name: "owner's browser only + another person's runner",
			ownerRunner: false,
			browser: true,
			otherRunner: true,
			expected: false,
		},
	])(
		"sets runnerConnected=$expected when $name",
		async ({ ownerRunner, browser, otherRunner, expected }, { db, eventBus, asPerson }) => {
			const owner = "rc-banner-alice";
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
				id: "rc-banner-thread",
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
			if (otherRunner) hub.addClient({ send() {} }, "rc-banner-bob", true);

			const { app } = await createServiceTestApp(db, eventBus, undefined, hub);
			try {
				await asPerson(owner, app);
				const sent = await app.request("/api/actions/send_message", {
					method: "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify({ threadId: "rc-banner-thread", text: "@claude look" }),
				});
				expect(sent.status, await sent.clone().text()).toBe(200);
				const listed = await app.request("/api/actions/search_users", {
					method: "POST",
					headers: { "Content-Type": "application/json" },
					body: JSON.stringify({ runs: true }),
				});
				const people = (await listed.json()) as ActionResult<UserRow[]>;
				if (!people.ok) throw new Error(JSON.stringify(people));
				const runRow = people.data.find((u) => u.run);
				expect(runRow).toBeDefined();
				expect(runRow?.runnerConnected).toBe(expected);
			} finally {
				await disposeApp(app);
			}
		},
	);
});
