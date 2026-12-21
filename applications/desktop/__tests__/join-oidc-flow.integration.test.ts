import { randomBytes, webcrypto } from "node:crypto";
import * as http from "node:http";
import type { AddressInfo } from "node:net";
import { disposeApp } from "@hyperidle/core-api/app";
import { expect, test } from "@hyperidle/db/test-fixtures";
import { EventBus } from "@hyperidle/event-bus";
import { exportJWK, generateKeyPair, SignJWT } from "jose";
import { afterAll, afterEach, beforeAll } from "vitest";
import { createTestApp } from "../../../layers/core-api/src/__testing__/test-utils.js";
import { cancelSignIn, type Provider, signIn } from "../src/sign-in.js";

const CLIENT_ID = "hyperidle-desktop";
const REDIRECT_URI = "http://127.0.0.1:52817/callback";
const PKCE_VALUE = /^[A-Za-z0-9._~-]{43,128}$/;

let issuer = "";
let oidcServer: http.Server;
const pendingCodes = new Map<string, { challenge: string; email: string }>();

let privateKey: CryptoKey;
let jwk: Record<string, unknown>;

function readBody(req: http.IncomingMessage): Promise<string> {
	return new Promise((resolve, reject) => {
		const chunks: Buffer[] = [];
		req.on("data", (chunk: Buffer) => chunks.push(chunk));
		req.on("end", () => resolve(Buffer.concat(chunks).toString()));
		req.on("error", reject);
	});
}

beforeAll(async () => {
	const pair = await generateKeyPair("RS256");
	privateKey = pair.privateKey;
	jwk = { ...(await exportJWK(pair.publicKey)), kid: "k1", alg: "RS256", use: "sig" };

	oidcServer = http.createServer((req, res) => {
		void handleRequest(req, res).catch(() => res.writeHead(500).end());
	});
	await new Promise<void>((resolve, reject) => {
		oidcServer.once("error", reject);
		oidcServer.listen(0, "127.0.0.1", resolve);
	});
	issuer = `http://127.0.0.1:${(oidcServer.address() as AddressInfo).port}`;
});

afterEach(cancelSignIn);

afterAll(
	() =>
		new Promise<void>((resolve) => {
			oidcServer.close(() => resolve());
		}),
);

async function handleRequest(req: IncomingMessage, res: http.ServerResponse): Promise<void> {
	const url = new URL(req.url ?? "/", `http://${req.headers.host}`);
	const json = (body: unknown, status = 200): void => {
		res.writeHead(status, { "Content-Type": "application/json" }).end(JSON.stringify(body));
	};

	if (url.pathname === "/.well-known/openid-configuration") {
		json({
			issuer,
			authorization_endpoint: `${issuer}/authorize`,
			token_endpoint: `${issuer}/token`,
			jwks_uri: `${issuer}/jwks`,
		});
		return;
	}

	if (url.pathname === "/jwks") {
		json({ keys: [jwk] });
		return;
	}

	if (url.pathname === "/authorize" && req.method === "GET") {
		const params = url.searchParams;
		const challenge = params.get("code_challenge") ?? "";
		const state = params.get("state");
		const email = params.get("login_hint");
		if (
			params.get("client_id") !== CLIENT_ID ||
			params.get("redirect_uri") !== REDIRECT_URI ||
			params.get("response_type") !== "code" ||
			!["openid", "email", "profile"].every((scope) =>
				params.get("scope")?.split(" ").includes(scope),
			) ||
			params.get("code_challenge_method") !== "S256" ||
			!PKCE_VALUE.test(challenge) ||
			!state ||
			(email !== "alice@example.com" && email !== "bob@example.com")
		) {
			json({ error: "invalid_request" }, 400);
			return;
		}

		const code = randomBytes(16).toString("hex");
		pendingCodes.set(code, { challenge, email });
		const dest = new URL(REDIRECT_URI);
		dest.searchParams.set("code", code);
		dest.searchParams.set("state", state);
		res.writeHead(302, { Location: dest.toString() }).end();
		return;
	}

	if (url.pathname === "/token" && req.method === "POST") {
		const body = new URLSearchParams(await readBody(req));
		const code = body.get("code") ?? "";
		const verifier = body.get("code_verifier") ?? "";
		const stored = pendingCodes.get(code);

		if (
			!stored ||
			body.get("client_id") !== CLIENT_ID ||
			body.get("redirect_uri") !== REDIRECT_URI ||
			body.get("grant_type") !== "authorization_code" ||
			!PKCE_VALUE.test(verifier)
		) {
			json({ error: "invalid_grant" }, 400);
			return;
		}

		const digest = await webcrypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
		if (
			Buffer.from(digest).toString("base64url") !== stored.challenge ||
			!pendingCodes.delete(code)
		) {
			json({ error: "invalid_grant" }, 400);
			return;
		}

		const idToken = await new SignJWT({
			email: stored.email,
			email_verified: true,
			name: stored.email === "alice@example.com" ? "Alice Test" : "Bob Test",
		})
			.setProtectedHeader({ alg: "RS256", kid: "k1" })
			.setIssuer(issuer)
			.setAudience(CLIENT_ID)
			.setSubject(stored.email)
			.setIssuedAt()
			.setExpirationTime("5m")
			.sign(privateKey);

		json({ id_token: idToken, access_token: "test-access-token", token_type: "bearer" });
		return;
	}

	res.writeHead(404).end();
}

test("a second person joins the existing team through desktop OIDC sign-in", async ({ db }) => {
	const app = await createTestApp({
		db,
		eventBus: new EventBus(),
		signIn: { issuer, clientId: CLIENT_ID },
	});
	try {
		const whereRes = await app.request("/api/join");
		expect(whereRes.status).toBe(200);
		const provider = (await whereRes.json()) as Provider;

		for (const person of [
			{ email: "alice@example.com", name: "Alice Test", company: "Acme" },
			{ email: "bob@example.com", name: "Bob Test" },
		]) {
			const idToken = await signIn(provider, async (url) => {
				// Simulate the browser choosing an account and following the redirect to the desktop.
				const authorize = new URL(url);
				authorize.searchParams.set("login_hint", person.email);
				// The desktop closes its listener after each callback. Use a new connection for each person.
				const callback = await fetch(authorize, {
					headers: { Connection: "close" },
					signal: AbortSignal.timeout(5000),
				});
				const message = await callback.text();
				expect(
					callback.status,
					`${person.name} sign-in response from ${new URL(callback.url).pathname}: ${message}`,
				).toBe(200);
				expect(callback.url.startsWith(`${REDIRECT_URI}?`)).toBe(true);
			});

			const joinRes = await app.request("/api/join", {
				method: "POST",
				headers: { Authorization: `Bearer ${idToken}`, "Content-Type": "application/json" },
				body: JSON.stringify(person.company ? { company: person.company } : {}),
			});
			expect(joinRes.status).toBe(200);
			const { key } = (await joinRes.json()) as { key: string };

			const meRes = await app.request("/api/actions/open_user", {
				method: "POST",
				headers: { "Content-Type": "application/json", "X-API-Key": key },
				body: "{}",
			});
			expect(meRes.status).toBe(200);
			expect(await meRes.json()).toMatchObject({
				ok: true,
				data: {
					user: {
						name: person.name,
						teams: expect.arrayContaining([expect.objectContaining({ name: "Acme" })]),
					},
				},
			});
		}
	} finally {
		await disposeApp(app);
	}
}, 10_000);
