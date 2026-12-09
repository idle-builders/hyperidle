import { err, isAsk, ok, type RegisteredTool } from "@hyperidle/harness-protocol";
import { recordReviewSession } from "@hyperidle/run-orchestration";
import type { RunnerDb } from "@hyperidle/runner-db";
import type { CoreDoor } from "./core-door.js";

/** One action as an agent's tool: its name, sentence and shape. */
export type ActionToolDeclaration = Omit<RegisteredTool<RunnerDb>, "handler">;

/**
 * Each action becomes a tool that calls the door as the session's agent, naming its run. When the
 * agent files a review or a question, the runner remembers which session filed it.
 */
export function actionToolsThroughDoor(
	catalog: readonly ActionToolDeclaration[],
	door: CoreDoor,
	keyFor: (agentId: string) => string | undefined,
): readonly RegisteredTool<RunnerDb>[] {
	return catalog.map((declaration) => ({
		...declaration,
		handler: async (args, ctx) => {
			const key = keyFor(ctx.agentId);
			if (!key) return err("no_key", "This agent has no key on this computer yet.");
			const result = await door.call<{ readonly message?: { readonly id: string } }>(
				key,
				declaration.name,
				args,
				{
					sessionId: ctx.sessionId,
					taskId: ctx.taskId || null,
					threadId: ctx.threadId ?? null,
				},
			);
			if (!result.ok) {
				return err(
					result.problems[0]?.code ?? "problem",
					result.problems.map((p) => p.message).join("; "),
				);
			}
			const filed = result.data.message?.id;
			// An ask: the session waits on the answer, which goes back into it (or resumes it).
			if (filed && isAsk(declaration.name, args as Record<string, unknown> | undefined)) {
				await recordReviewSession(
					ctx.db,
					{ reviewMessageId: filed, sessionId: ctx.sessionId },
					new Date().toISOString(),
				);
			}
			return ok(result.data);
		},
	}));
}
