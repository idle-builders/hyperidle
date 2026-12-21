import { createHash, timingSafeEqual } from "node:crypto";
import type { Context } from "hono";
import { validator } from "hono/validator";
import type { z } from "zod";
import { API_ERROR_CODES, type ApiErrorResponse } from "./api-types.js";

/** The run an agent's request comes from: which session, and the task or thread it works in. */
export interface RunContext {
	readonly sessionId: string;
	readonly taskId: string | null;
	readonly threadId: string | null;
}

/** The header an agent's runner sends its run context in, as JSON. Only an agent's key may send it. */
export const RUN_CONTEXT_HEADER = "X-HyperIdle-Run";

/** The run context a header carries, or undefined when it is missing or not one. */
export function parseRunContext(header: string | undefined): RunContext | undefined {
	if (!header) return undefined;
	try {
		const value = JSON.parse(header) as Record<string, unknown>;
		if (typeof value.sessionId !== "string" || value.sessionId === "") return undefined;
		return {
			sessionId: value.sessionId,
			taskId: typeof value.taskId === "string" && value.taskId !== "" ? value.taskId : null,
			threadId: typeof value.threadId === "string" && value.threadId !== "" ? value.threadId : null,
		};
	} catch {
		return undefined;
	}
}

/**
 * The authenticated Hono context type both HTTP applications run on.
 * `userId` is the caller the auth middleware resolved from the API key; `run` is set only for an
 * agent's key that names the run it comes from.
 */
export type HyperIdleEnv = {
	Variables: {
		userId: string;
		run?: RunContext;
	};
};

/**
 * Constant-time comparator for API keys.
 *
 * `crypto.timingSafeEqual` requires equal-length inputs and throws otherwise,
 * which is itself a length-leak via the throw vs return path. To handle the
 * different-length case safely we hash both inputs with SHA-256 first; the
 * digest is always 32 bytes so `timingSafeEqual` becomes total without
 * branching on input length.
 *
 * @lore: API key comparison — hash both with SHA-256 first; eliminates length-leak from timingSafeEqual on unequal lengths; two SHA-256 per auth request is fine
 */
export function constantTimeStringEqual(actual: string, expected: string): boolean {
	const a = createHash("sha256").update(actual).digest();
	const b = createHash("sha256").update(expected).digest();
	return timingSafeEqual(a, b);
}

/** Validate the JSON body and pass the schema's transformed value to the handler. */
export function validateBody<T extends z.ZodTypeAny>(schema: T) {
	async function parse(value: unknown, c: Context) {
		const result = await schema.safeParseAsync(value);
		if (result.success) return result.data;
		const response: ApiErrorResponse = {
			error: "Validation failed",
			code: API_ERROR_CODES.VALIDATION_ERROR,
			details: { issues: result.error.issues },
		};
		return c.json(response, 400);
	}
	// Hono otherwise infers the client's JSON from the transformed return value.
	return validator<z.input<T>, string, string, "json", string, typeof parse>("json", parse);
}
