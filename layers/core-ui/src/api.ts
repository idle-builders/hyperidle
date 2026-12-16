import type {
	ActionDeclaration,
	ActionResult,
	DOCUMENT_ACTIONS,
	PLATFORM_ACTIONS,
	SESSION_ACTIONS,
	TASK_ACTIONS,
	THREAD_ACTIONS,
	USER_ACTIONS,
	WORKFLOW_ACTIONS,
} from "@hyperidle/domain-model";

/** Every action the server runs at `POST /api/actions/<name>`, by name. */
type Actions = typeof THREAD_ACTIONS &
	typeof TASK_ACTIONS &
	typeof DOCUMENT_ACTIONS &
	typeof USER_ACTIONS &
	typeof PLATFORM_ACTIONS &
	typeof SESSION_ACTIONS &
	typeof WORKFLOW_ACTIONS;
export type ActionName = keyof Actions;
type Parts<D> = D extends ActionDeclaration<infer I, infer O> ? { input: I; output: O } : never;
export type InputOf<N extends ActionName> = Parts<Actions[N]>["input"];
export type OutputOf<N extends ActionName> = Parts<Actions[N]>["output"];

type SpokenText = { kind: "partial" | "final"; text: string } | { kind: "error"; message: string };

declare global {
	interface Window {
		/** Set by the desktop app's preload. */
		__HYPERIDLE__?: {
			readonly apiKey: string;
			/** The app version string from the desktop build (e.g. "1.0.0-rc.7"). */
			readonly appVersion?: string;
			/** The OS platform from Node's process.platform (e.g. "darwin", "win32", "linux"). */
			readonly platform?: string;
			/** Desktop only: sign in to a team's server, join it and reopen there as you. */
			readonly join?: (form: {
				address: string;
				team?: string;
			}) => Promise<{ ok: boolean; problem?: string; needsTeam?: boolean; cancelled?: boolean }>;
			/** Desktop only: stop a sign-in still waiting for the browser. */
			readonly cancelJoin?: () => Promise<void>;
			/** Desktop on a Mac only: write down what is said, on this computer. */
			readonly speech?: {
				/** Each result replaces the last; `final` is the last one of a recording. */
				start(onText: (text: SpokenText) => void, opts?: { utterances?: boolean }): Promise<void>;
				stop(): Promise<void>;
				/** In a huddle (`utterances`): the call's microphone sound, 16 kHz mono. */
				audio(samples: Float32Array): void;
			};
			/** Desktop only: query and control the local runner that holds agent keys. */
			readonly runner?: {
				/** Null when runner is not wired to this window. */
				state(agentId: string): Promise<{ held: boolean; movedAway: boolean } | null>;
				/** Adopt this agent to the local runner; resolves with the new state once the take completes. */
				moveHere(agentId: string): Promise<{ held: boolean; movedAway: boolean } | null>;
			};
			/** Desktop only: manage linked folders in an agent's space. */
			readonly folders?: {
				/** Open the native OS folder picker. Returns null if the user cancelled. */
				pick(): Promise<string | null>;
				/** List linked folders in the agent's space. */
				list(
					agentId: string,
				): Promise<
					ReadonlyArray<{ name: string; path: string; isGit: boolean; isMissing: boolean }>
				>;
				/** Link a folder. Returns an error code if it cannot be linked. */
				add(
					agentId: string,
					folderPath: string,
					name?: string,
				): Promise<{ ok: boolean; code?: string }>;
				/** Unlink a folder by name. Never deletes the real folder. */
				remove(agentId: string, folderName: string): Promise<{ ok: boolean; code?: string }>;
			};
		};
	}
}

// @lore: the key is a person's own key or the server's HYPERIDLE_API_KEY (nobody yet); any other is a bare 401. Dev falls back to the laptop default.
function apiKey(): string {
	return (
		window.__HYPERIDLE__?.apiKey ??
		import.meta.env.VITE_HYPERIDLE_API_KEY ??
		(import.meta.env.DEV ? "hyperidle-dev-local" : "")
	);
}

/** Agent programs run where the server runs: this computer, or — once joined — the team's server. */
export function programsAt(): string {
	return ["localhost", "127.0.0.1", "[::1]"].includes(location.hostname)
		? "on this computer"
		: "on the team's server";
}

/** POST with the API key: every action, and the few other writes. */
export function post(path: string, body?: unknown): Promise<Response> {
	return fetch(path, {
		method: "POST",
		headers: { "X-API-Key": apiKey(), "Content-Type": "application/json" },
		body: body === undefined ? undefined : JSON.stringify(body),
	});
}

/** GET with the API key, for the few reads that are not actions. */
export function get(path: string): Promise<Response> {
	return fetch(path, { headers: { "X-API-Key": apiKey() } });
}

/** Run one action. A refusal outside the action (bad key, bad input) comes back as a problem too. */
export async function call<N extends ActionName>(
	name: N,
	input: InputOf<N>,
): Promise<ActionResult<OutputOf<N>>> {
	const res = await post(`/api/actions/${name}`, input);
	const body = (await res.json()) as ActionResult<OutputOf<N>> | { error?: string; code?: string };
	if ("ok" in body) return body;
	return {
		ok: false,
		problems: [{ code: body.code ?? `http_${res.status}`, message: body.error ?? res.statusText }],
	};
}
