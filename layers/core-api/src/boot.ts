import type { HyperIdleDb } from "@hyperidle/db";
import { getDocument } from "@hyperidle/document";
import { EventBus } from "@hyperidle/event-bus";
import { findThread, listMessages } from "@hyperidle/thread";
import { createUpgradeTokenStore, listUsers, type UpgradeTokenStore } from "@hyperidle/user";
import type { Hono } from "hono";
import type { UpgradeWebSocket } from "hono/ws";
import type { ActionContext } from "./actions/action.js";
import { createJoinRoutes, type SignIn } from "./routes/join.js";

export type { SignIn };

import { createLogger } from "@hyperidle/diagnostics";
import { canRelayHuddleSignal, endLiveHuddles, findLiveHuddlesForPerson } from "@hyperidle/thread";
import { type ApiMiddlewareStack, createApiMiddlewareStack } from "./api-middleware-stack.js";
import {
	type AppOptions,
	createCoreApiApp,
	registerCoreApiPreAuthRoutes,
	takeAppActions,
	takeAppDisposers,
} from "./app.js";
import { registerWsRoute } from "./routes/ws.js";
import { WsConnectionHub } from "./ws-connection-hub.js";
import { createDbSubscribeAuthorizer } from "./ws-subscribe-authorizer.js";

export interface CoreApiBootOptions extends AppOptions {
	/** Explicit auth key for a composition root that must not depend on ambient env. */
	readonly authApiKey?: string;
	/**
	 * The Application's Node-specific WS-upgrade adapter (from
	 * `@hono/node-server`). When present — and `registerWebSocket` was not
	 * itself overridden (tests may still inject their own stub) — this boot
	 * wires the WS route onto its own `wsHub` internally.
	 */
	readonly upgradeWebSocket?: UpgradeWebSocket;
	/** Where people sign in to join a shared backend. Without it nobody can join. */
	readonly signIn?: SignIn;
}

export interface CoreApiBoot {
	readonly app: Hono;
	readonly registerPreAuthRoutes: (apiRouter: Hono) => void;
	/** A single instance — the rate limiter's buckets live in its closure. */
	readonly middleware: ApiMiddlewareStack;
	/** As a flat list — NOT a nested `disposeApp` thunk (see `takeAppDisposers`). */
	readonly disposers: ReadonlyArray<() => void>;
	/** Kept separate from `disposers` so the Application runs it as its own named, awaited shutdown phase. */
	readonly disposeWebSocket: () => void;
	readonly wsHub: WsConnectionHub;
	/** Present whenever WS support is being wired. */
	readonly upgradeTokenStore: UpgradeTokenStore | null;
	/**
	 * Call any registered action in-process as a specific actor — used by the
	 * remote-server integration tests to drive multi-actor scenarios without an
	 * HTTP actor-override header. Present whenever `db` is provided.
	 */
	readonly callActionAs?: (
		actionName: string,
		body: Record<string, unknown>,
		actorId: string,
	) => Promise<{
		readonly ok: boolean;
		readonly data?: unknown;
		readonly problems?: ReadonlyArray<{ readonly code: string }>;
	}>;
	/**
	 * Mint a WebSocket upgrade token for a specific actor — used by the
	 * remote-server integration tests to connect WebSocket clients as a
	 * non-default user. Present whenever WS support was wired.
	 */
	readonly mintWsTokenFor?: (actorId: string) => string;
}

export async function bootCoreApi(options?: CoreApiBootOptions): Promise<CoreApiBoot> {
	const db = options?.db;

	const authorizer = db
		? createDbSubscribeAuthorizer(db, {
				conversation: { getThreadById: (execDb, id) => findThread(execDb, { id }) },
				document: {
					getForSubscribe: async (execDb, id) => (await getDocument(execDb, id)) ?? undefined,
				},
				users: {
					listOwnedBy: (execDb, ownerId) => listUsers(execDb, { ownerUserId: ownerId }),
				},
			})
		: undefined;
	const wsHub =
		options?.wsHub instanceof WsConnectionHub ? options.wsHub : new WsConnectionHub(authorizer);

	let wsRouteDispose: (() => void) | null = null;
	const upgradeWebSocket = options?.upgradeWebSocket;

	// Deferred: set after createCoreApiApp returns; captured by closure.
	// @lore: callActionAs is built after app creation; relay/disconnect closures read it late — the ref is always populated before WS handlers fire
	let callActionAsDeferred:
		| ((
				actionName: string,
				body: Record<string, unknown>,
				actorId: string,
		  ) => Promise<{ ok: boolean; data?: unknown; problems?: ReadonlyArray<{ code: string }> }>)
		| undefined;

	const relaySignal =
		db && authorizer
			? async (from: string, huddleId: string, to: string, data: unknown): Promise<boolean> => {
					if (!(await canRelayHuddleSignal(db, huddleId, from, to))) return false;
					const [huddle] = await listMessages(db, { id: huddleId, limit: 1 });
					if (!huddle) return false;
					const topic = `thread:${huddle.threadId}`;
					const [fromAllowed, toAllowed] = await Promise.all([
						authorizer.canSubscribe(from, topic),
						authorizer.canSubscribe(to, topic),
					]);
					if (!(fromAllowed && toAllowed)) return false;
					wsHub.sendToIdentity(to, JSON.stringify({ type: "signal", from, huddleId, data }));
					return true;
				}
			: null;

	const onIdentityDisconnect = db
		? (identity: string): void => {
				// The socket is gone, so nobody waits on the result; a failure is only logged.
				findLiveHuddlesForPerson(db as HyperIdleDb, identity)
					.then((huddles) =>
						Promise.all(
							huddles.map((huddle) =>
								callActionAsDeferred?.(
									"adjust_thread",
									{ id: huddle.threadId, message: { id: huddle.id, huddle: "leave" } },
									identity,
								),
							),
						),
					)
					.catch((err: unknown) => {
						createLogger({ pkg: "server" }).error(
							`Leaving huddles after a dropped connection failed: ${err instanceof Error ? err.message : String(err)}`,
						);
					});
			}
		: null;

	// A huddle lives only as long as its people's connections, and none survive a restart.
	if (db) await endLiveHuddles(db as HyperIdleDb, new Date().toISOString());

	const registerWebSocket =
		options?.registerWebSocket ??
		(upgradeWebSocket
			? (apiRouter: Hono, tokenStore: UpgradeTokenStore) => {
					wsRouteDispose = registerWsRoute(
						apiRouter,
						tokenStore,
						upgradeWebSocket,
						wsHub,
						relaySignal,
						onIdentityDisconnect,
					);
				}
			: undefined);

	const layerOptions: CoreApiBootOptions = {
		...options,
		wsHub,
		getRunnerConnectionCount: (agentId, ownerId) =>
			wsHub.getRunnerConnectionCount(agentId, ownerId),
		...(registerWebSocket ? { registerWebSocket } : {}),
		...(options?.serviceBootstrap ? { serviceBootstrap: options.serviceBootstrap } : {}),
	};

	// Exists only when WS support is being wired.
	const tokenStore =
		options?.upgradeTokenStore ?? (registerWebSocket ? createUpgradeTokenStore() : null);

	const app = await createCoreApiApp({
		...layerOptions,
		...(tokenStore ? { upgradeTokenStore: tokenStore } : {}),
	});

	const disposeWebSocket = (): void => {
		wsRouteDispose?.();
	};

	const disposers: Array<() => void> = [...takeAppDisposers(app)];
	const rawActions = takeAppActions(app);

	const callActionEventBus = options?.eventBus ?? new EventBus();
	const callActionAs: CoreApiBoot["callActionAs"] =
		rawActions && db
			? async (actionName, body, actorId) => {
					const action = rawActions.find((a) => a.declaration.name === actionName);
					if (!action) throw new Error(`callActionAs: no "${actionName}" action`);
					const ctx: ActionContext = {
						actor: actorId,
						db: db as HyperIdleDb,
						eventBus: callActionEventBus,
						now: new Date().toISOString(),
					};
					const result = await action.run(ctx, body);
					return result.ok
						? { ok: true, data: result.data }
						: { ok: false, problems: result.problems };
				}
			: undefined;

	// Wire deferred ref so relay/disconnect closures can call actions.
	callActionAsDeferred = callActionAs;

	const mintWsTokenFor: CoreApiBoot["mintWsTokenFor"] = tokenStore
		? (actorId) => tokenStore.issue(actorId).token
		: undefined;

	return {
		app,
		registerPreAuthRoutes: (apiRouter) => {
			registerCoreApiPreAuthRoutes(apiRouter, layerOptions, tokenStore);
			// Before auth: a joiner has no key yet, only the sign-in's ID token.
			if (db && rawActions && options?.signIn)
				apiRouter.route(
					"/join",
					createJoinRoutes(db as HyperIdleDb, callActionEventBus, rawActions, options.signIn),
				);
		},
		middleware: createApiMiddlewareStack({
			...(db ? { db } : {}),
			...(options?.authApiKey !== undefined ? { apiKey: options.authApiKey } : {}),
		}),
		disposers,
		disposeWebSocket,
		wsHub,
		upgradeTokenStore: tokenStore,
		...(callActionAs ? { callActionAs } : {}),
		...(mintWsTokenFor ? { mintWsTokenFor } : {}),
	};
}
