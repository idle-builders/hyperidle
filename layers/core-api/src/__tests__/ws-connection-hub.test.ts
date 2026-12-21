/**
 * `WsConnectionHub` is pure connection/topic/authz/broadcast
 * transport — it owns zero event→topic routing of its own. These tests
 * exercise the transport mechanics directly via `broadcast(topic, data)` —
 * no EventBus involved, proving the class has no EventBus dependency at all.
 */
import { beforeEach, describe, expect, it } from "vitest";
import { type WsClient, WsConnectionHub } from "../ws-connection-hub.js";

function createMockClient(): WsClient & { messages: string[] } {
	const messages: string[] = [];
	return {
		messages,
		send(data: string) {
			messages.push(data);
		},
	};
}

describe("WsConnectionHub — pure transport", () => {
	let hub: WsConnectionHub;

	beforeEach(() => {
		hub = new WsConnectionHub();
	});

	it("delivers a direct broadcast() call to a subscribed client", () => {
		const client = createMockClient();
		hub.addClient(client);
		hub.subscribe(client, "conversations");

		hub.broadcast("conversations", JSON.stringify({ type: "update", topic: "conversations" }));

		expect(client.messages).toHaveLength(1);
		const received = JSON.parse(client.messages[0]!);
		expect(received.type).toBe("update");
		expect(received.topic).toBe("conversations");
	});

	it("does not deliver to clients not subscribed to the topic", () => {
		const subscribedClient = createMockClient();
		const unsubscribedClient = createMockClient();
		hub.addClient(subscribedClient);
		hub.addClient(unsubscribedClient);
		hub.subscribe(subscribedClient, "conversations");

		hub.broadcast("conversations", JSON.stringify({ type: "update" }));

		expect(subscribedClient.messages).toHaveLength(1);
		expect(unsubscribedClient.messages).toHaveLength(0);
	});

	it("stops delivering after unsubscribe from topic", () => {
		const client = createMockClient();
		hub.addClient(client);
		hub.subscribe(client, "conversations");
		hub.unsubscribe(client, "conversations");

		hub.broadcast("conversations", JSON.stringify({ type: "update" }));

		expect(client.messages).toHaveLength(0);
	});

	it("cleans up client on removeClient", () => {
		const client = createMockClient();
		hub.addClient(client);
		hub.subscribe(client, "conversations");
		hub.removeClient(client);

		hub.broadcast("conversations", JSON.stringify({ type: "update" }));

		expect(client.messages).toHaveLength(0);
		expect(hub.clientCount).toBe(0);
	});

	it("broadcasts to multiple subscribed clients", () => {
		const client1 = createMockClient();
		const client2 = createMockClient();
		hub.addClient(client1);
		hub.addClient(client2);
		hub.subscribe(client1, "conversations");
		hub.subscribe(client2, "conversations");

		hub.broadcast("conversations", JSON.stringify({ type: "update" }));

		expect(client1.messages).toHaveLength(1);
		expect(client2.messages).toHaveLength(1);
	});

	it("scopes delivery to the exact topic — a thread:<id> push never reaches a sibling thread", () => {
		const a = createMockClient();
		const b = createMockClient();
		hub.addClient(a);
		hub.addClient(b);
		hub.subscribe(a, "thread:thr-1");
		hub.subscribe(b, "thread:thr-2");

		hub.broadcast("thread:thr-1", JSON.stringify({ type: "update", topic: "thread:thr-1" }));

		expect(a.messages).toHaveLength(1);
		expect(b.messages).toHaveLength(0);
	});
});

it("drops queued frames from an old subscription and preserves the order of new frames", async () => {
	let release!: (allowed: boolean) => void;
	const check = new Promise<boolean>((resolve) => {
		release = resolve;
	});
	let next = Promise.resolve(true);
	const hub = new WsConnectionHub({ canSubscribe: () => next });
	const client = createMockClient();
	hub.addClient(client, "viewer");
	await hub.subscribe(client, "thread:example");
	next = check;
	hub.broadcast("thread:example", "old");
	await Promise.resolve();
	hub.unsubscribe(client, "thread:example");
	next = Promise.resolve(true);
	await hub.subscribe(client, "thread:example");
	hub.broadcast("thread:example", "first");
	hub.broadcast("thread:example", "second");
	release(true);
	await hub.flush();
	expect(client.messages).toEqual(["first", "second"]);
});

it("asks a client to read again when access ends or cannot be checked", async () => {
	const nudge = JSON.stringify({ type: "update", topic: "thread:example" });
	let check: () => Promise<boolean> = async () => true;
	const hub = new WsConnectionHub({ canSubscribe: () => check() });
	const client = createMockClient();
	hub.addClient(client, "viewer");
	await hub.subscribe(client, "thread:example");

	check = () => Promise.reject(new Error("database unavailable"));
	hub.broadcast("thread:example", "unchecked");
	await hub.flush();
	expect(client.messages).toEqual([nudge]);

	check = async () => true;
	hub.broadcast("thread:example", "recovered");
	await hub.flush();
	expect(client.messages).toEqual([nudge, "recovered"]);

	check = async () => false;
	hub.broadcast("thread:example", "secret");
	hub.broadcast("thread:example", "later secret");
	await hub.flush();
	expect(client.messages).toEqual([nudge, "recovered", nudge]);
});

it("keeps a shared topic silent on a failed delivery check and delivers after recovery", async () => {
	let unavailable = true;
	const hub = new WsConnectionHub({
		canSubscribe: async () => true,
		deliveryCheck: () => async () => {
			if (unavailable) throw new Error("database unavailable");
			return true;
		},
	});
	const client = createMockClient();
	hub.addClient(client, "viewer");
	await hub.subscribe(client, "conversations");
	hub.broadcast("conversations", "unchecked");
	await hub.flush();
	unavailable = false;
	hub.broadcast("conversations", "visible");
	await hub.flush();
	expect(client.messages).toEqual(["visible"]);
});
