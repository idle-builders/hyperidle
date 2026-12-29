// Serves the old app's stylesheets to a headless browser, without a server.
// Usage: the scripts beside this one take the old app's checkout as their first argument.
import { readFileSync } from "node:fs";
import { extname, join, resolve } from "node:path";
import { launch } from "../programs.mjs";

const TYPES = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".woff2": "font/woff2" };

export async function open(old, viewport, deviceScaleFactor = 1) {
	const ui = join(resolve(old), "layers/core-ui/src");
	readFileSync(join(ui, "tokens.css"));
	const browser = await launch(resolve(old));
	const page = await browser.newPage({ viewport, deviceScaleFactor });
	await page.route("http://parity/**", (route) => {
		const path = new URL(route.request().url()).pathname;
		const file = path.startsWith("/old/") ? join(ui, path.slice(5)) : join(import.meta.dirname, path);
		route.fulfill({ body: readFileSync(file), contentType: TYPES[extname(file)] });
	});
	return { browser, page };
}
