/**
 * Real failure outputs captured from the claude binary in a temp HOME.
 *
 * Captured 2026-12-05 using:
 *   HOME=<tmpdir> claude --print "say hi"           → not-logged-in
 *   HOME=<tmpdir> ANTHROPIC_API_KEY=sk-ant-invalid claude --print "say hi" → invalid-key
 *
 * These are the first stderr lines the binary emits before exiting non-zero.
 * The cli-harness-adapter yields each stderr line as a CliStderr error event;
 * the provisioner captures the first event's message as request.errorMessage.
 */

/** Stderr text when claude is not authenticated. */
export const CLAUDE_NOT_LOGGED_IN = "Not logged in · Please run /login";

/** Stderr text when an API key is supplied but invalid. */
export const CLAUDE_INVALID_API_KEY = "Invalid API key · Fix external API key";
