/** Characters kept on each side of the match. */
const AROUND = 60;

/**
 * The stretch of `text` around the first match of `query`, ignoring case, as plain words: Markdown
 * marks and line breaks dropped, cut at word ends with "…" where it was cut. Null when nothing
 * matches.
 */
export function excerpt(text: string, query: string): string | null {
	let plain = text
		.replace(/[#*`>]+/g, "")
		.replace(/\s+/g, " ")
		.trim();
	const needle = query.toLowerCase();
	let at = plain.toLowerCase().indexOf(needle);
	// Preserve literal matches such as #42 when stripping Markdown removes the query.
	if (at < 0) {
		plain = text;
		at = text.toLowerCase().indexOf(needle);
	}
	if (at < 0) return null;
	let start = Math.max(0, at - AROUND);
	let end = Math.min(plain.length, at + query.length + AROUND);
	if (start > 0) start = plain.indexOf(" ", start) + 1 || start;
	if (end < plain.length)
		end = plain.lastIndexOf(" ", end) > at ? plain.lastIndexOf(" ", end) : end;
	return `${start > 0 ? "…" : ""}${plain.slice(start, end).trim()}${end < plain.length ? "…" : ""}`;
}
