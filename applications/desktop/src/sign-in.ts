import * as crypto from "node:crypto";
import * as http from "node:http";

/**
 * Signing in through the person's own browser (OAuth code flow with PKCE): the sign-in service
 * sends the browser back to a page this app serves on the loopback address, and the app trades
 * the code for an ID token. The address is fixed because the sign-in service only sends people
 * back to addresses it knows.
 */
export const SIGN_IN_REDIRECT = "http://127.0.0.1:52817/callback";
const WAIT_MS = 5 * 60 * 1000;

/** The person (or a newer attempt) ended the wait; not a failure worth showing. */
export class SignInCancelled extends Error {
	constructor() {
		super("The sign-in was cancelled.");
	}
}

// @lore: one sign-in at a time — the redirect port is fixed, so an abandoned attempt would hold it and break every retry
let endWaiting: (() => void) | null = null;

/** Ends the sign-in that is waiting, if any, and frees the port. */
export function cancelSignIn(): void {
	endWaiting?.();
}

const listenProblem = (error: Error): Error =>
	(error as NodeJS.ErrnoException).code === "EADDRINUSE"
		? new Error(
				"Another program is using the port HyperIdle needs to sign you in. Close it and try again.",
			)
		: new Error("HyperIdle could not start listening for the sign-in. Try again.");

const base64Url = (buf: Buffer): string => buf.toString("base64url");

function waitForCode(state: string): Promise<string> {
	cancelSignIn();
	return new Promise((resolve, reject) => {
		const server = http.createServer((req, res) => {
			const url = new URL(req.url ?? "/", SIGN_IN_REDIRECT);
			if (url.pathname !== "/callback") return void res.writeHead(404).end();
			// @lore: a restored browser tab can replay a stale callback while the current attempt is waiting.
			if (url.searchParams.get("state") !== state) {
				res.writeHead(400, { "Content-Type": "text/plain; charset=utf-8" });
				res.end("Sign-in did not finish.");
				return;
			}
			const code = url.searchParams.get("code");
			const providerError = url.searchParams.get("error");
			const ok = code !== null && providerError === null;
			res.writeHead(ok ? 200 : 400, { "Content-Type": "text/plain; charset=utf-8" });
			res.end(ok ? "Signed in. You can close this tab." : "Sign-in did not finish.");
			const errorMessage = providerError
				? url.searchParams.get("error_description")?.trim() || `Sign-in denied: ${providerError}`
				: "The sign-in did not finish.";
			finish(ok ? null : new Error(errorMessage), code ?? "");
		});
		const timer = setTimeout(() => finish(new Error("The sign-in took too long.")), WAIT_MS);
		const finish = (error: Error | null, code = ""): void => {
			clearTimeout(timer);
			if (endWaiting === cancel) endWaiting = null;
			server.close();
			if (error) reject(error);
			else resolve(code);
		};
		const cancel = (): void => finish(new SignInCancelled());
		endWaiting = cancel;
		server.on("error", (error) => finish(listenProblem(error)));
		server.listen(52817, "127.0.0.1");
	});
}

/** Where the provider signs people in, as the server passes it on from the provider. */
export interface Provider {
	readonly clientId: string;
	readonly authorizationEndpoint: string;
	readonly tokenEndpoint: string;
}

/** The ID token for whoever signs in, after `openBrowser` shows them the sign-in page. */
export async function signIn(
	provider: Provider,
	openBrowser: (url: string) => Promise<void>,
): Promise<string> {
	const verifier = base64Url(crypto.randomBytes(32));
	const state = base64Url(crypto.randomBytes(16));
	const authorize = new URL(provider.authorizationEndpoint);
	authorize.search = new URLSearchParams({
		response_type: "code",
		client_id: provider.clientId,
		redirect_uri: SIGN_IN_REDIRECT,
		scope: "openid email profile",
		// The browser may already be signed in as someone else; joining as them by accident is worse than a click.
		prompt: "select_account",
		code_challenge: base64Url(crypto.createHash("sha256").update(verifier).digest()),
		code_challenge_method: "S256",
		state,
	}).toString();
	const code = waitForCode(state);
	code.catch(() => undefined);
	await openBrowser(authorize.toString());
	const res = await fetch(provider.tokenEndpoint, {
		method: "POST",
		headers: { "Content-Type": "application/x-www-form-urlencoded" },
		body: new URLSearchParams({
			grant_type: "authorization_code",
			code: await code,
			redirect_uri: SIGN_IN_REDIRECT,
			client_id: provider.clientId,
			code_verifier: verifier,
		}),
	});
	const body = (await res.json().catch(() => ({}))) as { id_token?: string };
	if (!body.id_token) throw new Error("The sign-in service gave no ID token.");
	return body.id_token;
}
