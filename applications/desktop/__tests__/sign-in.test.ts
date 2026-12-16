import { once } from "node:events";
import { afterEach, expect, it, vi } from "vitest";
import { cancelSignIn, SIGN_IN_REDIRECT, SignInCancelled, signIn } from "../src/sign-in.js";

const PROVIDER = {
	clientId: "desktop",
	authorizationEndpoint: "https://id.example.com/authorize",
	tokenEndpoint: "https://id.example.com/token",
};

afterEach(() => {
	cancelSignIn();
	vi.unstubAllGlobals();
});

const realFetch = globalThis.fetch;
const stateFrom = (url: string) => new URL(url).searchParams.get("state") ?? "";
const callback = (query: string) =>
	realFetch(`${SIGN_IN_REDIRECT}?${query}`, { headers: { Connection: "close" } });
const probeListener = () =>
	realFetch(new URL("/", SIGN_IN_REDIRECT), { headers: { Connection: "close" } });

async function answerWithoutCode(url: string): Promise<void> {
	const response = await callback(`state=${stateFrom(url)}`);
	expect(response.status).toBe(400);
}

it("asks the sign-in service to let the person pick an account, so a browser already signed in as someone else does not join as them", async () => {
	let shown = "";
	const signingIn = signIn(PROVIDER, async (url) => {
		shown = url;
		cancelSignIn();
	});

	await expect(signingIn).rejects.toBeInstanceOf(SignInCancelled);
	expect(new URL(shown).searchParams.get("prompt")).toBe("select_account");
});

it("a second sign-in ends the one still waiting, so an abandoned attempt never blocks a retry", async () => {
	const first = signIn(PROVIDER, async () => undefined);
	const firstEnded = first.catch((e: Error) => e);
	expect((await probeListener()).status).toBe(404);

	const second = signIn(PROVIDER, answerWithoutCode);
	await expect(second).rejects.toThrow("The sign-in did not finish.");
	expect(await firstEnded).toBeInstanceOf(SignInCancelled);
});

it("cancelling closes the port so it can be used again", async () => {
	const waiting = signIn(PROVIDER, async () => undefined).catch((e: Error) => e);
	expect((await probeListener()).status).toBe(404);
	cancelSignIn();
	expect(await waiting).toBeInstanceOf(SignInCancelled);

	await expect(signIn(PROVIDER, answerWithoutCode)).rejects.toThrow("The sign-in did not finish.");
});

it.each([
	[
		"a provider description",
		"error=access_denied&error_description=User+is+not+allowed",
		"User is not allowed",
	],
	[
		"an error code when the description is empty",
		"error=access_denied&error_description=",
		"Sign-in denied: access_denied",
	],
	[
		"a generic error when the error code is missing",
		"error_description=User+is+not+allowed",
		"The sign-in did not finish.",
	],
])("shows %s", async (_scenario, query, message) => {
	const signingIn = signIn(PROVIDER, async (url) => {
		await callback(`${query}&state=${stateFrom(url)}`);
	});

	await expect(signingIn).rejects.toThrow(message);
});

it.each([
	["a stale code", "code=old&state=stale-state"],
	["a stale provider error", "error=access_denied&state=stale-state"],
])("returns 400 for %s and exchanges the next valid code", async (_scenario, staleQuery) => {
	const exchange = vi
		.fn<typeof fetch>()
		.mockResolvedValue(new Response(JSON.stringify({ id_token: "test-id-token" })));
	vi.stubGlobal("fetch", exchange);

	const idToken = await signIn(PROVIDER, async (url) => {
		const stale = await callback(staleQuery);
		expect(stale.status).toBe(400);

		const valid = await callback(`code=real&state=${stateFrom(url)}`);
		expect(valid.status).toBe(200);
	});

	expect(idToken).toBe("test-id-token");
	expect(exchange).toHaveBeenCalledExactlyOnceWith(
		PROVIDER.tokenEndpoint,
		expect.objectContaining({ body: expect.any(URLSearchParams) }),
	);
	const body = exchange.mock.calls[0]?.[1]?.body as URLSearchParams;
	expect(body.get("code")).toBe("real");
});

it("says plainly when something else holds the port, never the raw code", async () => {
	const http = await import("node:http");
	const blocker = http.createServer().listen(52817, "127.0.0.1");
	await once(blocker, "listening");
	try {
		const err = (await signIn(PROVIDER, async () => undefined).catch((e: Error) => e)) as Error;
		expect(err.message).toMatch(/another program/i);
		expect(err.message).not.toMatch(/EADDRINUSE/);
	} finally {
		blocker.close();
	}
});
