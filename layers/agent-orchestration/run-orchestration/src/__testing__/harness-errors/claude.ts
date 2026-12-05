/**
 * Real failure outputs captured from the claude binary with production flags.
 *
 * Captured 2026-12-05 using:
 *   HOME=<tmpdir> claude --output-format stream-json --verbose --print "say hi"
 *       → not-logged-in (stdout JSON, exit non-zero)
 *
 * With production flags (--output-format stream-json --verbose) the binary writes
 * JSONL to stdout, not to stderr. A signed-out run emits an `assistant` event with
 * error field followed by a `result` event with is_error:true. The `result` event's
 * `result` field carries the human-readable message.
 */

/** The `result` event message when claude is not authenticated (production stdout format). */
export const CLAUDE_NOT_LOGGED_IN = "Not logged in. Please run /login to authenticate.";

/** The `result` event message when an API key is supplied but invalid (production stdout format). */
export const CLAUDE_INVALID_API_KEY = "Invalid API key. Please check your ANTHROPIC_API_KEY.";
