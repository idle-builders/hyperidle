// The old web app with a document open to be written, in a browser, for asking it what its editor does.
// Needs Node 24, HYPERIDLE_PG_BIN, the built `hyperidle-parity` (CARGO_TARGET_DIR) and an old
// checkout whose npm packages are installed and whose web app pictures.sh has built once.
import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as path from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { stopOrphanPostgres } from "./cleanup.mjs";
import { launch, temporaryFolder, runWatched, startWatched } from "./programs.mjs";

const MOMENT = "2030-01-07T10:00:00Z";
const KEY = "parity-finn-key";

export async function withOldEditor(old, use, { width = 1440, height = 900, scheme = "light" } = {}) {
	const root = path.resolve(import.meta.dirname, "../..");
	const target = process.env.CARGO_TARGET_DIR ?? path.join(root, "target");
	const commit = execFileSync("git", ["rev-parse", "HEAD"], { cwd: old, encoding: "utf-8" }).trim();
	const dist = path.join(target, "parity-web", commit);
	if (!fs.existsSync(path.join(dist, "index.html"))) throw new Error("Run pictures.sh first");
	// Short, so that the database's socket fits.
	const temp = temporaryFolder("/tmp/hio-");
	fs.mkdirSync(path.join(temp, "full"), { mode: 0o700 });
	const env = { HOME: temp, PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`, LANG: "en_US.UTF-8" };
	const closers = [];
	try {
		runWatched(path.join(target, "debug/hyperidle-parity"), [path.join(temp, "full"), MOMENT], {
			env: { ...env, HYPERIDLE_PG_BIN: process.env.HYPERIDLE_PG_BIN },
			cwd: root,
			timeout: 120000,
			killSignal: "SIGKILL",
			stdio: ["ignore", "ignore", "pipe"],
		});
		const server = startWatched(
			path.join(old, "node_modules/.bin/tsx"),
			[path.join(import.meta.dirname, "old-server.mjs"), old, path.join(temp, "full")],
			{ cwd: old, env: { ...env, HYPERIDLE_API_KEY: KEY }, stdio: ["pipe", "pipe", "ignore"] },
		);
		closers.push(
			() =>
				new Promise((done) => {
					if (!server.pid || server.exitCode !== null || server.signalCode !== null) return done();
					const hard = setTimeout(() => server.kill("SIGKILL"), 5000);
					server.once("exit", () => {
						clearTimeout(hard);
						done();
					});
					server.kill("SIGTERM");
				}),
		);
		const lines = createInterface({ input: server.stdout })[Symbol.asyncIterator]();
		server.stdin.write("seeded\n");
		let port;
		while (!port) {
			const { value, done } = await lines.next();
			if (done) throw new Error("The old server stopped");
			if (value.startsWith("PARITY ")) port = value.slice(7);
		}
		const require = createRequire(path.join(old, "layers/core-ui/package.json"));
		const vite = await import(pathToFileURL(require.resolve("vite")).href);
		const web = await vite.preview({
			root: path.join(old, "layers/core-ui"),
			configFile: false,
			logLevel: "silent",
			build: { outDir: dist },
			preview: {
				host: "127.0.0.1",
				port: 0,
				proxy: { "/api": { target: `http://127.0.0.1:${port}`, ws: true } },
			},
		});
		closers.push(() => web.close());
		const browser = await launch(old, { args: ["--disable-gpu"] });
		closers.push(() => browser.close());
		const context = await browser.newContext({
			viewport: { width, height },
			colorScheme: scheme,
			reducedMotion: "reduce",
		});
		await context.addInitScript((apiKey) => {
			window.__HYPERIDLE__ = { apiKey };
		}, KEY);
		// Nothing is saved: every document stays as the demo company has it.
		await context.route("**/api/actions/edit_*", (route) =>
			route.fulfill({ json: { ok: true, data: {} } }),
		);
		const page = await context.newPage();
		page.setDefaultTimeout(10000);
		await page.goto(`http://127.0.0.1:${web.httpServer.address().port}/knowledge/demo-doc-trials`, {
			waitUntil: "networkidle",
		});
		await page.getByRole("button", { name: /Edit$/ }).first().click();
		await page.getByText("✎ Editing").waitFor();
		await use(page);
	} finally {
		for (const close of closers.reverse()) await close().catch(() => {});
		await stopOrphanPostgres(temp);
		fs.rmSync(temp, { recursive: true, force: true });
	}
}

/** Puts `markdown` in the editor on `page` as if it had just been opened: no history, caret first. */
export async function open(page, markdown) {
	await page.evaluate((md) => {
		const editor = document.querySelector(".doc-text .tiptap").editor;
		editor.view.dom.blur();
		editor.commands.setContent(md, { emitUpdate: false });
		const s = editor.state;
		editor.view.updateState(
			s.constructor.create({ schema: s.schema, doc: s.doc, plugins: s.plugins }),
		);
		editor.commands.setTextSelection(1);
		editor.view.dispatch(editor.state.tr.setMeta("addToHistory", false));
	}, markdown);
}
