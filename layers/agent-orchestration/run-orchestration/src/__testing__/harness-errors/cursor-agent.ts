/**
 * Real failure outputs captured from the cursor-agent binary in a temp HOME.
 *
 * Captured 2026-12-05 using:
 *   HOME=<tmpdir> CURSOR_API_KEY=cursor-invalid cursor-agent --print --model auto "say hi"
 *     → invalid-key
 *   HOME=<tmpdir> CURSOR_API_ENDPOINT=http://127.0.0.1:9 CURSOR_API_KEY=cursor-test \
 *     cursor-agent --print --model auto "say hi"
 *     → unreachable
 *
 * cursor-agent uses CliHarnessAdapter; stderr lines become CliStderr error events.
 * The provisioner captures the first event as request.errorMessage.
 *
 * Note: ANSI escape codes are stripped by the binary before the first word.
 */

/** Stderr line when the CURSOR_API_KEY is invalid. */
export const CURSOR_INVALID_API_KEY = "Warning: The provided API key is invalid.";

/** Stderr line when the Cursor API endpoint is unreachable. */
export const CURSOR_UNREACHABLE =
	"Failed to reach the Cursor API. If you are behind a corporate proxy, set the HTTPS_PROXY environment variable.";
