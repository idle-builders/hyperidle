/** Pure connection/topic/broadcast transport — no event routing, no domain knowledge. Every domain that wants to push calls `broadcast(topic, data)` directly. */
export interface WsClient {
	send(data: string): void;
}

/** Result of a subscribe attempt. `forbidden` = not authorized; `unknown_client` = never registered via `addClient`. */
export type SubscribeResult = "ok" | "forbidden" | "unknown_client";

/** The authorization seam `createDbSubscribeAuthorizer` (ws-subscribe-authorizer.ts) satisfies. */
type DeliveryCheck = (sender: string) => Promise<boolean>;

export interface SubscribeAuthorizer {
	deliveryCheck?(topic: string, data: string): DeliveryCheck | undefined;
	canSubscribe(senderId: string, topic: string): Promise<boolean>;
}

export class WsConnectionHub {
	// Each entry is a subscription generation. A re-subscribe gets a new entry.
	private clients = new Map<WsClient, Map<string, { ready: boolean }>>();
	private deliveries = new Map<WsClient, Promise<void>>();
	private clientIdentities = new Map<WsClient, string>();
	private runnerClients = new Set<WsClient>();

	constructor(private readonly authorizer?: SubscribeAuthorizer) {}

	/** Register a new client. The `senderId` is the authenticated identity. */
	addClient(client: WsClient, senderId?: string, runner = false): void {
		this.clients.set(client, new Map());
		if (senderId) {
			this.clientIdentities.set(client, senderId);
			if (runner) this.runnerClients.add(client);
		}
	}

	/** Remove a client. */
	removeClient(client: WsClient): void {
		this.clients.delete(client);
		this.clientIdentities.delete(client);
		this.runnerClients.delete(client);
	}

	private async authorized(
		client: WsClient,
		topic: string,
		check?: DeliveryCheck,
	): Promise<boolean> {
		const sender = this.clientIdentities.get(client);
		if (!(sender && this.authorizer)) return false;
		if (check) return await check(sender);
		return await this.authorizer.canSubscribe(sender, topic);
	}

	async subscribe(client: WsClient, topic: string): Promise<SubscribeResult> {
		const topics = this.clients.get(client);
		if (!topics) return "unknown_client";
		const subscription = topics.get(topic) ?? { ready: false };
		topics.set(topic, subscription);
		const allowed = !this.authorizer || (await this.authorized(client, topic).catch(() => false));
		if (this.clients.get(client) !== topics) return "unknown_client";
		if (topics.get(topic) !== subscription) return "forbidden";
		if (!allowed) {
			topics.delete(topic);
			return "forbidden";
		}
		subscription.ready = true;
		return "ok";
	}

	/** Unsubscribe a client from a topic. */
	unsubscribe(client: WsClient, topic: string): SubscribeResult {
		const topics = this.clients.get(client);
		if (!topics) return "unknown_client";
		topics.delete(topic);
		return "ok";
	}

	private send(client: WsClient, data: string): void {
		try {
			client.send(data);
		} catch {
			this.removeClient(client);
		}
	}

	/** Broadcast a message to all clients subscribed to a topic. */
	broadcast(topic: string, data: string): void {
		const check = this.authorizer?.deliveryCheck?.(topic, data);
		const recheck =
			this.authorizer && (topic.startsWith("thread:") || topic.startsWith("document:"));
		for (const [client, topics] of this.clients) {
			const subscription = topics.get(topic);
			if (!subscription?.ready) continue;
			if (!(recheck || check)) {
				this.send(client, data);
				continue;
			}
			const stillSubscribed = () =>
				this.clients.get(client) === topics && topics.get(topic) === subscription;
			const pending = (this.deliveries.get(client) ?? Promise.resolve())
				.then(async () => {
					if (!stillSubscribed()) return;
					const allowed = await this.authorized(client, topic, check).catch(() => undefined);
					if (!stillSubscribed()) return;
					if (allowed) {
						this.send(client, data);
						return;
					}
					// A failed check says nothing about access, so only a refusal ends the subscription.
					if (!recheck) return;
					if (allowed === false) topics.delete(topic);
					// Without the content: the client reads again and the action decides what it may see.
					this.send(client, JSON.stringify({ type: "update", topic }));
				})
				.finally(() => {
					if (this.deliveries.get(client) === pending) this.deliveries.delete(client);
				});
			this.deliveries.set(client, pending);
		}
	}

	async flush(): Promise<void> {
		await Promise.all(this.deliveries.values());
	}

	/** Get the number of connected clients. */
	get clientCount(): number {
		return this.clients.size;
	}

	/** How many active WS connections the given identity holds. Used for dropped-connection cleanup. */
	getIdentityConnectionCount(identity: string): number {
		let count = 0;
		for (const [, id] of this.clientIdentities) {
			if (id === identity) count++;
		}
		return count;
	}

	/** A new run has no agent socket until its owner's runner claims it. */
	getRunnerConnectionCount(agentId: string, ownerId?: string | null): number {
		let count = 0;
		for (const [client, id] of this.clientIdentities) {
			if (id === agentId || (id === ownerId && this.runnerClients.has(client))) count++;
		}
		return count;
	}

	/** Send data to all connections of a specific identity (for WebRTC signal relay). */
	sendToIdentity(identity: string, data: string): void {
		for (const [client, id] of this.clientIdentities) {
			if (id === identity) {
				try {
					client.send(data);
				} catch {
					this.removeClient(client);
				}
			}
		}
	}
}
