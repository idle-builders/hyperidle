/**
 * Real failure outputs captured from claude 2.1.332 with production flags:
 *   HOME=<tmpdir> claude -p "say hi" --model haiku --output-format stream-json --verbose
 *
 * Both errors arrive on stdout as an `assistant` line with `"error":"authentication_failed"`
 * followed by a `result` line with `"is_error":true`; the `result` field carries the text
 * below. Exit code is 1 in both cases.
 */

/** The `result` event message when claude is not authenticated (production stdout format). */
export const CLAUDE_NOT_LOGGED_IN = "Not logged in · Please run /login";

/** The `result` event message when an API key is supplied but invalid (production stdout format). */
export const CLAUDE_INVALID_API_KEY = "Invalid API key · Fix external API key";
