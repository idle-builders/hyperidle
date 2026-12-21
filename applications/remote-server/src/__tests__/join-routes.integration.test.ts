/**
 * Proves the remote-server composition root mounts `/api/join` only when sign-in is configured.
 */

import { once } from "node:events";
import * as http from "node:http";
import type { AddressInfo } from "node:net";
import { describe, expect, test } from "@hyperidle/db/test-fixtures";
import { afterEach, beforeEach, vi } from "vitest";
import { createServer } from "../create-server.js";

describe("createServer join routes", () => {
	beforeEach(() => {
		vi.stubEnv("HYPERIDLE_API_KEY", "test-key-join-routes");
		vi.stubEnv("HYPERIDLE_CREDENTIAL_KEY", "join-routes-invariant-secret-32!!");
	});

	afterEach(() => {
		vi.unstubAllEnvs();
	});

	test("mounts /api/join when signIn is provided and omits it otherwise", async ({ db }) => {
		let issuer = "";
		const provider = http.createServer((req, res) => {
			if (req.url === "/.well-known/openid-configuration") {
				res.writeHead(200, { "Content-Type": "application/json" });
				res.end(
					JSON.stringify({
						issuer,
						authorization_endpoint: `${issuer}/authorize`,
						token_endpoint: `${issuer}/token`,
						jwks_uri: `${issuer}/jwks`,
					}),
				);
				return;
			}
			res.writeHead(404).end();
		});
		provider.listen(0, "127.0.0.1");
		await once(provider, "listening");
		issuer = `http://127.0.0.1:${(provider.address() as AddressInfo).port}`;

		try {
			const withJoin = await createServer(0, {
				db,
				hostname: "127.0.0.1",
				signIn: { issuer, clientId: "remote-client" },
			});
			try {
				const port = (withJoin.httpServer.address() as AddressInfo).port;
				const res = await fetch(`http://127.0.0.1:${port}/api/join`);
				expect(res.status).toBe(200);
				expect(await res.json()).toEqual({
					clientId: "remote-client",
					authorizationEndpoint: `${issuer}/authorize`,
					tokenEndpoint: `${issuer}/token`,
				});
			} finally {
				await withJoin.dispose();
			}

			const withoutJoin = await createServer(0, { db, hostname: "127.0.0.1" });
			try {
				const port = (withoutJoin.httpServer.address() as AddressInfo).port;
				const res = await fetch(`http://127.0.0.1:${port}/api/join`, {
					headers: { "X-API-Key": "test-key-join-routes" },
				});
				expect(res.status).toBe(404);
			} finally {
				await withoutJoin.dispose();
			}
		} finally {
			await new Promise<void>((resolve) => provider.close(() => resolve()));
		}
	}, 30_000);
});
