/**
 * Test support: one run that asks and waits, driven on a real harness. The answer goes into the
 * still-open session; then the process is killed while waiting and a fresh adapter resumes the
 * same conversation by its id. Returns what each step saw; the caller asserts.
 */

import type { HarnessAdapter, HarnessEvent, SessionConfig } from "@hyperidle/harness-protocol";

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
}): Promise<WaitingRunObservations> {
	const { makeAdapter, config, track } = options;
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
			"What number did I ask you to remember? Reply with only that number.",
		)) ?? "unsupported";
	await until(() => /7/.test(textOf(events, answerFrom)) || ended, 120_000, "the answered turn");
	await new Promise((resolve) => setTimeout(resolve, QUIET_MS));
	const openAfterAnswer = !ended;
	const answerText = textOf(events, answerFrom);
	const nativeIdAfterAnswer = adapter.getNativeSessionId?.(handle);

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
	};
	if (!(nativeId && adapter.resumeSession)) {
		return { ...base, resumedText: "", resumedNativeId: undefined };
	}
	const fresh = makeAdapter();
	if (!fresh.resumeSession) return { ...base, resumedText: "", resumedNativeId: undefined };
	const resumed = await fresh.resumeSession(
		nativeId,
		"Say the number I asked you to remember once more. Reply with only that number.",
		{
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

	return { ...base, resumedText: textOf(resumedEvents, 0), resumedNativeId };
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
	];
	return checks.filter(([held]) => !held).map(([, broke]) => broke);
}
