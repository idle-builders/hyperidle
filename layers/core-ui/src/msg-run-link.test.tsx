import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { Msg } from "./Msg";

it.each([
	{ sender: "with a page action", onWhoClick: () => {}, buttonCount: 2 },
	{ sender: "without a page action", onWhoClick: undefined, buttonCount: 0 },
])("renders sender controls $sender", ({ onWhoClick, buttonCount }) => {
	const html = renderToStaticMarkup(
		<Msg who="CC" program="claude" name="Claude for Finn" at="12:00" onWhoClick={onWhoClick}>
			<p>hello</p>
		</Msg>,
	);
	const buttons = html.match(/<button\b[^>]*>.*?<\/button>/g) ?? [];
	expect(buttons).toHaveLength(buttonCount);
	const identities = buttons.map((button) => button.replace(/<[^>]+>/g, ""));
	expect(identities).toEqual(onWhoClick ? ["CC", "Claude for Finn"] : []);
});
