import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it } from "vitest";
import { ThisAppSection } from "./People";

it("shows the installed version and links to its report form", () => {
	const html = renderToStaticMarkup(
		createElement(ThisAppSection, {
			app: { what: "Lives on this computer", why: "only the people on it see this work" },
			version: "1.0.0-rc.7",
			platform: "darwin",
		}),
	);
	expect(html).toContain("This app");
	expect(html).toContain("Version 1.0.0-rc.7");
	const href = html.match(/<a href="([^"]+)"[^>]*>.*Report a problem.*<\/a>/)?.[1];
	const url = new URL(href?.replaceAll("&amp;", "&") ?? "");
	expect(url.origin + url.pathname).toBe("https://github.com/idle-builders/hyperidle/issues/new");
	expect(url.searchParams.get("body")).toContain("**Version**: 1.0.0-rc.7\n**OS**: darwin");
});
