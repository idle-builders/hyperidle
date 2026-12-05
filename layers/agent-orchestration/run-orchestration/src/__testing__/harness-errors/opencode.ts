/**
 * Real failure outputs captured from the opencode binary in a temp HOME.
 *
 * Captured 2026-12-05 using:
 *   HOME=<tmpdir> OPENROUTER_API_KEY=sk-or-v1-invalid \
 *     opencode run --model openrouter/z-ai/glm-4.7-flash "say hi"
 *
 * opencode uses the OpenCodeServeAdapter (HTTP serve API).  Errors arrive via
 * the SSE session.error event from the opencode server process; the adapter
 * emits them as HarnessEvent { type: "error", message: errorMsg, code: errorName }.
 * The provisioner captures the first such event as request.errorMessage.
 */

/** session.error message from opencode when the openrouter key is invalid. */
export const OPENCODE_USER_NOT_FOUND = "User not found.";
