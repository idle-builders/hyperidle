/**
 * Test support: one run that asks and waits, driven on a real harness against a real MCP bridge.
 * The answer goes into the still-open session; then the process is killed while waiting and a
 * fresh adapter resumes the same conversation by its id. Both later turns must call a bridge tool,
 * so a reconnected or resumed program that lost its tools shows. Returns what each step saw.
 */

import { serve } from "@hono/node-server";
import {
	type HarnessAdapter,
	type HarnessEvent,
	ok,
	type RegisteredTool,
	type SessionConfig,
	type SessionResumeConfig,
	type ToolRegistry,
} from "@hyperidle/harness-protocol";
import { toClaudeToolSpec, toRegistered } from "@hyperidle/tool-handlers";
import { Hono } from "hono";
import z from "zod";
import { createMcpToolBridge } from "../mcp-tool-bridge.js";

export interface WaitingRunObservations {
	/** Stream still open some seconds after the first turn finished. */
	readonly openAfterFirstTurn: boolean;
	readonly deliverResult: "delivered" | "unsupported";
	/** Text of the turn the answer started. */
	readonly answerText: string;
	/** Stream still open after the answered turn, because the run still waits. */
	readonly openAfterAnswer: boolean;
	readonly nativeIdAtStart: string | undefined;
	readonly nativeIdAfterAnswer: string | undefined;
	/** Text of the turn a fresh adapter resumed after the kill. */
	readonly resumedText: string;
	readonly resumedNativeId: string | undefined;
	/** Numbers the answered turn recorded through the bridge tool. */
	readonly recordedOnAnswer: readonly number[];
	/** Numbers the resumed turn recorded through the bridge tool. */
	readonly recordedOnResume: readonly number[];
}

/** The bridge fields a harness needs, given the bridge's URL and token. */
type BridgeFields = Pick<SessionResumeConfig, "mcpConnectionInfo" | "mcpTokenEnv">;

function recordNumberTool(recorded: number[]): ToolRegistry {
	const definitions: readonly RegisteredTool[] = [
		toRegistered({
			name: "record_number",
			description: "Record a number for the person.",
			inputSchema: z.object({ number: z.number() }),
			handler: async () => ok({ recorded: true }),
		}),
	];
	return {
		definitions,
		invoke: (_name, args) => {
			const parsed = z.object({ number: z.coerce.number() }).safeParse(args);
			if (parsed.success) recorded.push(parsed.data.number);
			return Promise.resolve(ok({ recorded: true }));
		},
		toClaudeToolSpecs: () => definitions.map((d) => toClaudeToolSpec(d)),
	};
}

const QUIET_MS = 5_000;

function textOf(events: readonly HarnessEvent[], from: number): string {
	return events
		.slice(from)
		.filter((e): e is Extract<HarnessEvent, { type: "completion" }> => e.type === "completion")
		.map((e) => e.text)
		.join("");
}

async function until(check: () => boolean, timeoutMs: number, what: string): Promise<void> {
	const deadline = Date.now() + timeoutMs;
	while (!check()) {
		if (Date.now() > deadline) throw new Error(`timed out waiting for ${what}`);
		await new Promise((resolve) => setTimeout(resolve, 250));
	}
}

export async function driveWaitingRun(options: {
	readonly makeAdapter: () => HarnessAdapter;
	readonly config: Omit<SessionConfig, "instruction" | "holdOpen">;
	readonly track: (adapter: HarnessAdapter, handle: { sessionId: string }) => void;
	/** Points the harness at the bridge: writes its config file, or returns the fields it reads. */
	readonly connect: (bridge: { url: string; token: string }) => Promise<BridgeFields>;
	/** The tool's name as this harness shows it to the model. */
	readonly toolName: (bare: string) => string;
}): Promise<WaitingRunObservations> {
	const { config } = options;
	const recorded: number[] = [];
	const bridge = createMcpToolBridge();
	const api = new Hono();
	api.route("/", bridge.router);
	const app = new Hono();
	app.route("/api", api);
	let port = 0;
	const server = await new Promise<ReturnType<typeof serve>>((resolve) => {
		const s = serve({ fetch: app.fetch, port: 0 }, (info) => {
			port = info.port;
			resolve(s);
		});
	});
	const opened = await bridge.open({
		sessionId: config.sessionId,
		registry: recordNumberTool(recorded),
	});
	try {
		const fields = await options.connect({
			url: `http://127.0.0.1:${port}/api/mcp/${opened.token}`,
			token: opened.token,
		});
		return await runScenario({ ...options, config: { ...config, ...fields } }, fields, recorded);
	} finally {
		await bridge.close(opened.token);
		await new Promise<void>((resolve) => server.close(() => resolve()));
	}
}

async function runScenario(
	options: {
		readonly makeAdapter: () => HarnessAdapter;
		readonly config: Omit<SessionConfig, "instruction" | "holdOpen">;
		readonly track: (adapter: HarnessAdapter, handle: { sessionId: string }) => void;
		readonly toolName: (bare: string) => string;
	},
	fields: BridgeFields,
	recorded: number[],
): Promise<WaitingRunObservations> {
	const { makeAdapter, config, track } = options;
	const tool = options.toolName("record_number");
	const adapter = makeAdapter();
	const handle = await adapter.startSession({
		...config,
		instruction: "Remember the number 7. Reply with only the word ready.",
		// The run has asked and waits for the whole first part of this scenario.
		holdOpen: () => true,
	});
	track(adapter, handle);

	const events: HarnessEvent[] = [];
	let ended = false;
	const drain = (async () => {
		for await (const event of adapter.streamEvents(handle)) events.push(event);
		ended = true;
	})();

	await until(() => /ready/i.test(textOf(events, 0)) || ended, 120_000, "the first reply");
	await new Promise((resolve) => setTimeout(resolve, QUIET_MS));
	const openAfterFirstTurn = !ended;
	const nativeIdAtStart = adapter.getNativeSessionId?.(handle);

	const answerFrom = events.length;
	const deliverResult =
		(await adapter.deliver?.(
			handle,
			`What number did I ask you to remember? Call the \`${tool}\` tool with it, then reply with only that number.`,
		)) ?? "unsupported";
	await until(() => /7/.test(textOf(events, answerFrom)) || ended, 120_000, "the answered turn");
	await new Promise((resolve) => setTimeout(resolve, QUIET_MS));
	const openAfterAnswer = !ended;
	const answerText = textOf(events, answerFrom);
	const nativeIdAfterAnswer = adapter.getNativeSessionId?.(handle);
	const recordedOnAnswer = recorded.splice(0);

	// The process dies while the run still waits.
	await adapter.stopSession(handle);
	await drain;

	const nativeId = nativeIdAfterAnswer ?? nativeIdAtStart;
	const base = {
		openAfterFirstTurn,
		deliverResult,
		answerText,
		openAfterAnswer,
		nativeIdAtStart,
		nativeIdAfterAnswer,
		recordedOnAnswer,
	};
	const notResumed = { resumedText: "", resumedNativeId: undefined, recordedOnResume: [] };
	if (!(nativeId && adapter.resumeSession)) return { ...base, ...notResumed };
	const fresh = makeAdapter();
	if (!fresh.resumeSession) return { ...base, ...notResumed };
	const resumed = await fresh.resumeSession(
		nativeId,
		`Call the \`${tool}\` tool once more with the number I asked you to remember, then reply with only that number.`,
		{
			...fields,
			sandboxPath: config.sandboxPath,
			modelTier: config.modelTier,
			...(config.selectedModel ? { selectedModel: config.selectedModel } : {}),
			...(config.agentSpace ? { agentSpace: config.agentSpace } : {}),
		},
	);
	track(fresh, resumed);
	const resumedEvents: HarnessEvent[] = [];
	for await (const event of fresh.streamEvents(resumed)) resumedEvents.push(event);
	const resumedNativeId = fresh.getNativeSessionId?.(resumed);
	await fresh.stopSession(resumed);

	return {
		...base,
		resumedText: textOf(resumedEvents, 0),
		resumedNativeId,
		recordedOnResume: recorded.splice(0),
	};
}

/**
 * What did not hold of "the same run continued through the answer and, after the kill, through a
 * resume by its id" — empty when all of it did.
 */
export function waitingRunBreaks(seen: WaitingRunObservations): string[] {
	const checks: [boolean, string][] = [
		[seen.openAfterFirstTurn, "the session closed after the first turn"],
		[seen.deliverResult === "delivered", `deliver said ${seen.deliverResult}`],
		[/7/.test(seen.answerText), `the answered turn forgot the number: ${seen.answerText}`],
		[seen.openAfterAnswer, "the session closed while still waiting"],
		[Boolean(seen.nativeIdAtStart), "the harness gave no conversation id"],
		[seen.nativeIdAfterAnswer === seen.nativeIdAtStart, "the conversation id changed"],
		[/7/.test(seen.resumedText), `the resumed turn forgot the number: ${seen.resumedText}`],
		[seen.resumedNativeId === seen.nativeIdAtStart, "the resume opened another conversation"],
		[
			seen.recordedOnAnswer.includes(7),
			`the answered turn did not call the tool with 7: ${JSON.stringify(seen.recordedOnAnswer)}`,
		],
		[
			seen.recordedOnResume.includes(7),
			`the resumed turn did not call the tool with 7: ${JSON.stringify(seen.recordedOnResume)}`,
		],
	];
	return checks.filter(([held]) => !held).map(([, broke]) => broke);
}
