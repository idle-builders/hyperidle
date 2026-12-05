/**
 * Real failure outputs captured from the codex binary in a temp HOME.
 *
 * Captured 2026-12-05 using:
 *   HOME=<tmpdir> OPENAI_API_KEY=sk-invalid codex exec "say hi" → invalid-key / ws-auth-failure
 *
 * Codex discards stderr at the adapter level (pipe drain), so error messages
 * come from the WebSocket protocol failure text that appears in the binary's
 * own output lines.  When auth fails the binary retries the WebSocket
 * connection and eventually prints the HTTP 401 message before exiting.
 *
 * The codex-app-server-adapter buffers the last stderr lines and emits them as
 * CliStderr error events when the process exits non-zero; the provisioner
 * captures the first event as request.errorMessage.
 */

/**
 * Stderr line emitted by codex on every connection attempt when no valid auth
 * is present (empty HOME / wrong key).
 */
export const CODEX_WS_CONNECT_FAIL = "failed to connect to Responses WebSocket stage=Unknown";

/**
 * Stderr line from codex's HTTP fallback when the bearer token is rejected
 * (401 Unauthorized).
 */
export const CODEX_AUTH_REJECTED =
	"unexpected status 401 Unauthorized: Missing bearer or basic authentication in header";

/**
 * Error notification message codex emits via method:"error" when the OpenAI API
 * rejects the requested model at the ChatGPT-account login tier.
 *
 * Captured 2026-12-05 through the real CodexAppServerAdapter with a live ChatGPT
 * login.  Session was started with model:"gpt-nonexistent-model-x" using the
 * codex-bad-model.integration.test.ts harness-lane test; the raw notification line
 * {"method":"error","params":{"error":{"message":"The 'gpt-nonexistent-model-x'
 * model is not supported when using Codex with a ChatGPT account.",
 * "codexErrorInfo":"modelNotFound",...},"willRetry":false,...}} appeared in
 * session.notificationLines after streamEvents completed.
 */
export const CODEX_API_MODEL_NOT_SUPPORTED =
	"The 'gpt-nonexistent-model-x' model is not supported when using Codex with a ChatGPT account.";
