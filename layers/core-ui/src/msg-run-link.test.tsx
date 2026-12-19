/**
 * Run sender names in messages must be clickable: a run's reply is the entry point to its page,
 * which is where Folders live. Without onWhoClick the name is a span; with it, a button.
 */
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { Msg } from "./Msg";

const noop = () => {};

it("renders a button for run sender name when onWhoClick is supplied", () => {
	const html = renderToStaticMarkup(
		<Msg
			who="CC"
			human={false}
			program="claude"
			name="Claude for Finn"
			about="code"
			at="12:00"
			onWhoClick={noop}
		>
			<p>hello</p>
		</Msg>,
	);
	expect(html).toContain("<button");
	expect(html).toContain("Claude for Finn");
});

it("renders a span for run sender name when onWhoClick is not supplied", () => {
	const html = renderToStaticMarkup(
		<Msg who="CC" human={false} program="claude" name="Claude for Finn" about="code" at="12:00">
			<p>hello</p>
		</Msg>,
	);
	expect(html).toContain("<span");
	expect(html).toContain("Claude for Finn");
	// No button for the name when no click handler
	expect(html).not.toMatch(/<button[^>]*>Claude for Finn/);
});
