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
 * Warning notification message codex emits when the requested model is not in
 * its local model metadata registry.  Codex checks model metadata before any
 * API call, so this fires even without authentication.
 *
 * Captured 2026-12-05 in a temp CODEX_HOME (empty auth) using:
 *   mkdir -p /tmp/probe/.codex && HOME=/tmp/probe codex app-server --stdio
 *   then thread/start with model: "gpt-nonexistent-model-x"
 */
export const CODEX_MODEL_NOT_FOUND =
	"Model metadata for `gpt-nonexistent-model-x` not found. Defaulting to fallback metadata; this can degrade performance and cause issues.";
