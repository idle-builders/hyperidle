// The work of tools/parity/pictures.sh, which builds the programs and then starts this.
import { execFileSync, spawnSync } from "node:child_process";
import { once } from "node:events";
import * as fs from "node:fs";
import * as http from "node:http";
import * as net from "node:net";
import { createRequire } from "node:module";
import * as path from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { stopOrphanPostgres, stopPostgres } from "./cleanup.mjs";
import { launch, startWatched, watchPictures } from "./programs.mjs";
import { nativeKeys, nativeKeySteps, oldKeys } from "./keys.mjs";

const [old, out, target, prefix, only] = process.argv.slice(2);
const root = path.resolve(import.meta.dirname, "../..");
const bin = path.join(target, "debug");
// Both apps are pictured as of this moment. It is years ahead, so no schedule of the demo
// company falls due while its server runs; only the browser's clock has to be told.
const MOMENT = "2030-01-07T10:00:00Z";
// Electron passes app.getVersion() from the packaged desktop app.
const VERSION = JSON.parse(
	fs.readFileSync(path.join(old, "applications/desktop/package.json"), "utf-8"),
).version;
const LOOKS = [
	{ look: "light", width: 1440, height: 900, scheme: "light" },
	{ look: "dark", width: 1440, height: 900, scheme: "dark" },
	{ look: "narrow", width: 900, height: 800, scheme: "light" },
	// Not a picture: every Tab stop, ⇧Tab stop and name of the screen, as text (keys.mjs).
	{ look: "keys", width: 1440, height: 900, scheme: "light" },
].filter((l) => (only ? l.look === only : l.look !== "keys"));
// Any other window, as <width>x<height>, to see what folds where.
const sized = /^(\d+)x(\d+)$/.exec(only ?? "");
if (sized) LOOKS.push({ look: only, width: Number(sized[1]), height: Number(sized[2]), scheme: "light" });
const allScreens = JSON.parse(fs.readFileSync(path.join(import.meta.dirname, "screens.json"), "utf-8"));
const screens = allScreens
	.filter((s) => (prefix.includes(",") ? prefix.split(",").includes(s.name) : s.name.startsWith(prefix)));
if (!screens.length || !LOOKS.length) throw new Error(`No screen "${prefix}" or look "${only}"`);
const hasNative = (screen) => Array.isArray(screen.native);
const picture = (screen, side, look) =>
	path.join(out, [screen.name, side, look].filter(Boolean).join("-") + (look === "keys" ? ".txt" : ".png"));

// One fixed folder, short enough for a socket: paths shown on a screen are the same every run.
const TEMP = "/tmp/hiw.pictures";
const children = [];
const closers = [];
let failed = 0;
const fail = (what, why) => {
	// Ctrl-C stops every program; what that breaks is not news.
	if (cleaning) return;
	failed++;
	console.error(`FAILED ${what}: ${String(why).trim().split("\n")[0]}`);
};

/** Tries once a second until `take` says true, and says each minute what it waits for. */
async function waitFor(what, take) {
	for (let waits = 0; !(await take()); waits++) {
		if (waits % 60 === 0) console.error(`Waiting for ${what}`);
		await new Promise((done) => setTimeout(done, 1000));
	}
}

async function lock() {
	await waitFor(`another run to finish its pictures (${TEMP}/pid)`, () => {
		// The run before may have just removed the folder.
		fs.mkdirSync(TEMP, { mode: 0o700, recursive: true });
		// Claim the pid file atomically, including when two runs find a stale folder.
		const lock = spawnSync("shlock", ["-p", String(process.pid), "-f", `${TEMP}/pid`]);
		if (lock.error) throw lock.error;
		return lock.status === 0;
	});
	if (fs.readdirSync(TEMP).some((entry) => entry !== "pid")) {
		// After SIGKILL, watched.sh polls once a second and gives children two seconds to exit.
		await new Promise((done) => setTimeout(done, 3000));
		await clearProfiles();
	}
}

const stop = (child) =>
	new Promise((done) => {
		if (!child.pid || child.exitCode !== null || child.signalCode !== null) return done();
		const hard = setTimeout(() => {
			try {
				process.kill(-child.pid, "SIGKILL");
			} catch {}
		}, 15000);
		child.once("exit", () => {
			clearTimeout(hard);
			done();
		});
		child.kill("SIGTERM");
	});

// Seen once on a busy Mac: something still wrote into the folder while it was removed.
const remove = (folder) => fs.rmSync(folder, { recursive: true, force: true, maxRetries: 10 });

async function clearProfiles() {
	await stopOrphanPostgres(TEMP);
	for (const entry of fs.readdirSync(TEMP)) if (entry !== "pid") remove(path.join(TEMP, entry));
}

/** Ends a group of screens. Its database is thousands of files, and a full run has over a hundred. */
async function finish(child, dir) {
	await stop(child);
	// Both sides use the demo company's folder until the end.
	if (dir === path.join(TEMP, "full")) return;
	await stopPostgres(dir);
	// One that did not stop keeps its folder, so that the end of the run can find it.
	if (!fs.existsSync(path.join(dir, "postgres/postmaster.pid"))) remove(dir);
}

let cleaning;
function clean() {
	cleaning ??= (async () => {
		// A server can wait for a connection held by the browser or a native child.
		const closing = Promise.allSettled(closers.map(async (close) => close()));
		await Promise.all(children.map(stop));
		await Promise.race([closing, new Promise((done) => setTimeout(done, 5000).unref())]);
		await clearProfiles();
		// The pid file goes last: from then on the folder can be a waiting run's.
		fs.rmSync(path.join(TEMP, "pid"), { force: true });
		try {
			fs.rmdirSync(TEMP);
		} catch (error) {
			if (!["ENOTEMPTY", "ENOENT"].includes(error.code)) throw error;
		}
	})();
	return cleaning;
}

/**
 * What the desktop app answers about this computer: a screen's `device` over an agent held here
 * with no linked folders. Both apps are told the same, so no real folder is linked.
 */
const device = (screen) => {
	const state = { held: true, movedAway: false, ...screen.device?.state };
	const rows = (names) => names.map((name) => ({ name, path: `/work/${name}` }));
	return {
		state,
		take: screen.device?.take ?? state,
		folders: rows(screen.device?.folders ?? []),
		add: screen.device?.add ?? { ok: true },
	};
};

/** The host's socket, with its answers about this computer replaced by `said.now`. */
async function runnerStandIn(dir, said) {
	const socket = path.join(dir, "host.sock");
	const real = path.join(dir, "host.real");
	fs.renameSync(socket, real);
	const answer = ({ type, reqId }) => {
		const { state, take, folders, add } = said.now;
		if (type === "state" || type === "take") {
			return { type: "state", reqId, ...(type === "take" ? take : state) };
		}
		return { type: "folders", reqId, data: type === "folder_list" ? folders : add };
	};
	const server = net.createServer((client) => {
		let read = Buffer.alloc(0);
		const hear = (data) => {
			read = Buffer.concat([read, data]);
			if (read.length < 4) return;
			const call = read.subarray(0, 4).toString() === "call";
			if (call && !read.includes(10)) return;
			client.off("data", hear);
			if (call) return client.end(JSON.stringify(answer(JSON.parse(read.subarray(40)))));
			const host = net.connect(real, () => host.write(read));
			client.pipe(host).pipe(client);
			host.on("error", () => client.destroy());
		};
		client.on("data", hear);
		client.on("error", () => {});
	});
	await new Promise((done) => server.listen(socket, done));
	closers.push(() => new Promise((done) => server.close(done)));
}

// Its own process group, so Ctrl-C reaches only this script, which then stops them in order.
function start(program, args, options) {
	if (cleaning) throw new Error("Stopping");
	const child = startWatched(program, args, options);
	children.push(child);
	return child;
}

const env = (more) => ({
	HOME: TEMP,
	LANG: "en_US.UTF-8",
	PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`,
	...more,
});

/** A folder holding the demo company, or with `empty`, nothing yet. */
async function profile(name, empty, inbox = "", rows = "") {
	const dir = path.join(TEMP, name);
	fs.mkdirSync(dir, { mode: 0o700 });
	if (!empty) {
		const child = start(path.join(bin, "hyperidle-parity"), [dir, MOMENT], {
			env: env({
				HYPERIDLE_PG_BIN: process.env.HYPERIDLE_PG_BIN,
				HYPERIDLE_PARITY_INBOX: inbox,
				HYPERIDLE_PARITY_ROWS: rows && path.join(import.meta.dirname, rows),
			}),
			stdio: ["ignore", "pipe", "pipe"],
		});
		let log = "";
		for (const stream of [child.stdout, child.stderr]) {
			stream.on("data", (data) => (log = (log + data).slice(-4000)));
		}
		await new Promise((done, stopped) =>
			child.once("exit", (code) =>
				code === 0 ? done() : stopped(new Error(log.trim() || `hyperidle-parity exited ${code}`)),
			),
		);
	}
	return dir;
}

/** The demo data names these ports, so they are the same every run. */
const listen = (server, port) =>
	waitFor(`port ${port}, which another program uses`, async () => {
		server.listen(port, "127.0.0.1");
		try {
			await once(server, "listening");
			return true;
		} catch (error) {
			if (error.code !== "EADDRINUSE") throw error;
			return false;
		}
	});

/** The web address review-preview-world.json names, served while the pictures are taken. */
async function site() {
	const server = http.createServer((_, res) => {
		res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
		res.end(`<!doctype html><style>body{font:16px/1.5 -apple-system,sans-serif;margin:24px;background:#fff;color:#111}</style>
<h1>Help: trials</h1><p>A trial lasts fourteen days.</p><p>Add a card any time to keep your work.</p>`);
	});
	await listen(server, 47611);
	closers.push(() => new Promise((done) => server.close(done)));
	// Servers to join: one that never answers, one with no sign-in.
	for (const [port, answer] of [
		[47612, () => {}],
		[47613, (_, res) => res.writeHead(404).end()],
	]) {
		const join = http.createServer(answer);
		await listen(join, port);
		closers.push(() => {
			join.closeAllConnections();
			return new Promise((done) => join.close(done));
		});
	}
}

/* The old app: the built web app, in front of its server. */

const require = createRequire(path.join(old, "layers/core-ui/package.json"));
const load = (name) => import(pathToFileURL(require.resolve(name)).href);
const FINN_KEY = "parity-finn-key";

async function webBuild(vite) {
	const commit = execFileSync("git", ["rev-parse", "HEAD"], { cwd: old, encoding: "utf-8" }).trim();
	const dist = path.join(target, "parity-web", commit);
	if (fs.existsSync(path.join(dist, "index.html"))) return dist;
	process.env.VITE_HYPERIDLE_API_KEY = FINN_KEY;
	const partial = `${dist}.partial`;
	await vite.build({
		root: path.join(old, "layers/core-ui"),
		logLevel: "error",
		build: { outDir: partial, emptyOutDir: true },
	});
	fs.renameSync(partial, dist);
	return dist;
}

async function oldServer(dir) {
	const child = start(
		path.join(old, "node_modules/.bin/tsx"),
		[path.join(import.meta.dirname, "old-server.mjs"), old, dir],
		{ cwd: old, env: env({ HYPERIDLE_API_KEY: FINN_KEY }), stdio: ["pipe", "pipe", "pipe"] },
	);
	let log = "";
	child.stderr.on("data", (data) => (log = (log + data).slice(-4000)));
	const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
	const say = async (line) => {
		child.stdin.write(`${line}\n`);
		for (;;) {
			const { value, done } = await lines.next();
			if (done) throw new Error(`The old server stopped:\n${log}`);
			if (value.startsWith("PARITY ")) return value.slice(7);
		}
	};
	return { child, say };
}

async function webApp(vite, dist, port) {
	const server = await vite.preview({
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
	closers.push(() => server.close());
	return `http://127.0.0.1:${server.httpServer.address().port}`;
}

/**
 * Until every request is answered and no new one follows. Playwright's "networkidle" comes once
 * per page load, so it says nothing about what a click asks for.
 */
async function answered(page, open) {
	const end = Date.now() + 15000;
	for (let still = 0; still < 6; still++) {
		await page.waitForTimeout(25);
		if (open.size) still = -1;
		if (Date.now() > end) throw new Error(`No answer from ${[...open].map((r) => r.url()).join(", ")}`);
	}
}

async function oldStep(page, step, open) {
	const [[verb, value]] = Object.entries(step);
	// The old page's folder question is answered by its stand-in.
	if (verb === "folder") return;
	if (verb === "click") await page.locator(value).first().click();
	else if (verb === "hover") await page.locator(value).first().hover();
	else if (verb === "type") await page.keyboard.type(value);
	else if (verb === "paste") await page.keyboard.insertText(value);
	else if (verb === "press") {
		for (let i = 0; i < (step.times ?? 1); i++) await page.keyboard.press(value);
	} else if (verb === "wait") await page.getByText(value).first().waitFor();
	else if (verb === "scroll") {
		const [x, y, dy, dx = 0] = value;
		await page.mouse.move(x, y);
		await page.mouse.wheel(-dx, -dy);
		// The wheel is taken on a later frame.
		await page.waitForTimeout(200);
	} else if (verb === "pick") {
		await page.locator(value).first().click({ clickCount: 3 });
	} else if (verb === "pull") {
		const [from, dx, dy] = value;
		const { x, y, width, height } = await page.locator(from).first().boundingBox();
		await page.mouse.move(x + width / 2, y + height / 2);
		await page.mouse.down();
		await page.mouse.move(x + width / 2 + dx, y + height / 2 + dy, { steps: 5 });
		await page.mouse.up();
	} else if (verb === "drag") {
		const [from, to] = value;
		await page.locator(from).first().dispatchEvent("dragstart");
		await page.locator(to).first().dispatchEvent("dragover");
	} else throw new Error(`Unknown step "${verb}"`);
	await answered(page, open);
}

async function oldPicture(browser, address, screen, { look, width, height, scheme }) {
	const context = await browser.newContext({
		viewport: { width, height },
		deviceScaleFactor: 2,
		colorScheme: scheme,
		reducedMotion: "reduce",
		timezoneId: "UTC",
		locale: "en-GB",
	});
	try {
		context.setDefaultTimeout(15000);
		await context.clock.setFixedTime(MOMENT);
		await context.route(
			(url) => url.hostname !== "127.0.0.1",
			(route) => route.abort(),
		);
		// main.tsx sets data-shell="desktop" when this bridge exists, giving the desktop top inset.
		await context.addInitScript(
			([apiKey, { state, take, folders, add }, appVersion, join, speech, mic]) => {
				// A silent stream in place of the microphone, and a helper that has heard one thing.
				if (mic) navigator.mediaDevices.getUserMedia = async () => {
					if (mic === "waiting") return new Promise(() => {});
					if (mic === "refused") throw new DOMException("Permission denied", "NotAllowedError");
					return new AudioContext().createMediaStreamDestination().stream;
				};
				window.__HYPERIDLE__ = {
					apiKey,
					// What the desktop app tells the page about itself.
					appVersion,
					platform: "darwin",
					// The join page's desktop half: the screen says what comes back, or nothing does.
					join: () => (join ? Promise.resolve(join) : new Promise(() => {})),
					speech: speech
						? { start: async (hear) => hear({ kind: "partial", text: speech }), stop: async () => {}, audio: () => {} }
						: undefined,
					cancelJoin: async () => {},
					runner: { state: async () => state, moveHere: async () => take },
					folders: {
						pick: async () => "/work/picked",
						list: async () => folders,
						add: async () => add,
						remove: async () => ({ ok: true }),
					},
				};
			},
			[FINN_KEY, device(screen), VERSION, screen.join ?? null, screen.speech ?? null, screen.mic ?? false],
		);
		// Opening a thing marks it read, which would change what the next screen shows.
		await context.route("**/api/actions/edit_*", (route) =>
			route.fulfill({
				// A screen that shows a change being refused says which words.
				json: screen.refuse
					? { ok: false, problems: [{ code: "refused", message: screen.refuse }] }
					: { ok: true, data: {} },
			}),
		);
		if (screen.writes) {
			await context.route("**/api/actions/{edit_plugin,edit_workflow}", (route) => route.continue());
		}
		// The change a screen makes is never answered, or answered with nothing done.
		const open = new Set();
		if (screen.stub === "hang") {
			await context.route("**/api/actions/edit_workflow", (route) => void open.delete(route.request()));
		}
		const page = await context.newPage();
		page.on("request", (request) => open.add(request));
		for (const end of ["requestfinished", "requestfailed"]) page.on(end, (request) => open.delete(request));
		await page.goto(address + (screen.start ?? screen.address), { waitUntil: "networkidle" });
		for (const step of screen.old ?? []) await oldStep(page, step, open);
		await page.evaluate(() => document.fonts.ready);
		await answered(page, open);
		// Lets what a last answer changed be painted, and a press's look be gone.
		await page.waitForTimeout(250);
		const landed = new URL(page.url());
		const expected = new URL(screen.address, address);
		const isFailed = screen.name.startsWith("failed-");
		if (!screen.fresh && Boolean(screen.empty) !== (landed.pathname === "/start")) {
			throw new Error(`Landed on ${landed.pathname} instead of ${screen.address}`);
		}
		const failedEl = page.locator(".failed");
		const showedError = await failedEl.isVisible().catch(() => false);
		if (showedError !== isFailed) {
			throw new Error(
				showedError
					? `Showed error: ${(await failedEl.innerText()).replace(/\s+/g, " ").trim()}`
					: "Expected an error screen",
			);
		}
		const parts = expected.pathname.split("/").filter(Boolean);
		if (!screen.fresh && parts.length >= 2 && landed.pathname !== expected.pathname) {
			throw new Error(`Landed on ${landed.pathname} instead of ${expected.pathname}`);
		}
		if (!screen.fresh && parts.length === 1 && !landed.pathname.startsWith(`/${parts[0]}`)) {
			throw new Error(`Landed on ${landed.pathname} instead of ${expected.pathname}`);
		}
		for (const key of ["part", "app", "review"]) {
			if (
				expected.searchParams.has(key) &&
				landed.searchParams.get(key) !== expected.searchParams.get(key)
			) {
				throw new Error(`Missing ?${key}=${expected.searchParams.get(key)} on ${landed.href}`);
			}
		}
		if (landed.pathname.split("/").filter(Boolean).length >= 2) {
			const pane = page.locator("section.detail, section.thread, section.rev, .wide").first();
			await pane.filter({ hasText: /\S/ }).waitFor({ timeout: 5000 });
			if (!(await pane.innerText().catch(() => "")).trim()) {
				throw new Error(`Detail pane empty on ${landed.pathname}`);
			}
		}
		if (screen.device && screen.old?.some((step) => step.scroll)) {
			// Once the documents and sessions arrive the box may be taller than at the wheel event.
			await page.locator(".detail-scroll").evaluate((el) => { el.scrollTop = el.scrollHeight; });
			const hover = screen.old.at(-1)?.hover;
			if (hover) await page.locator(hover).first().hover();
		}
		if (look === "keys") return await oldKeys(page, picture(screen, "old", "keys"));
		await page.screenshot({
			path: picture(screen, "old", look),
			animations: "disabled",
			caret: "hide",
		});
	} finally {
		await context.close();
	}
}

/** Resolves a screen's optional `"setup"` (a list of `[action, body]` calls, or another screen's name). */
function setupOf(screen) {
	if (!screen.setup) return null;
	if (Array.isArray(screen.setup)) return screen.setup;
	const target = allScreens.find((s) => s.name === screen.setup);
	if (!target || !Array.isArray(target.setup)) {
		throw new Error(`Unknown setup "${screen.setup}" on "${screen.name}"`);
	}
	return target.setup;
}

/** A setup entry's third part is the key of who makes the call, else Finn. */
async function applySetup(port, setup) {
	for (const [action, body, key = FINN_KEY] of setup) {
		const res = await fetch(`http://127.0.0.1:${port}/api/actions/${action}`, {
			method: "POST",
			headers: { "X-API-Key": key, "Content-Type": "application/json" },
			body: JSON.stringify(body),
		});
		const data = await res.json();
		if (!data.ok) throw new Error(`Setup ${action} failed: ${JSON.stringify(data)}`);
	}
}

function groupsOf(list) {
	const groups = new Map();
	for (const screen of list) {
		const setup = setupOf(screen);
		const inbox = screen.inbox ?? "";
		const rows = screen.rows ?? "";
		// A "fresh" screen's steps finish the first start, and a "writes" one saves what it types:
		// no other screen can share either's folder.
		const empty = Boolean(screen.empty || screen.fresh);
		const fresh = screen.fresh || screen.writes ? screen.name : "";
		const key = JSON.stringify({ empty, setup, inbox, rows, fresh });
		let group = groups.get(key);
		if (!group) {
			group = { key, empty, fresh, setup, inbox, rows, screens: [] };
			groups.set(key, group);
		}
		group.screens.push(screen);
	}
	// Nor can two looks of one.
	return [...groups.values()].flatMap((group) =>
		group.fresh
			? LOOKS.map((look) => ({ ...group, looks: [look] }))
			: [{ ...group, looks: LOOKS }],
	);
}

async function oldSide(browser) {
	const vite = await load("vite");
	const dist = await webBuild(vite);
	let setupN = 0;
	for (const group of groupsOf(screens)) {
		const changed = group.setup || group.inbox || group.rows;
		const tag = group.fresh
			? `old-fresh-${setupN++}`
			: group.empty
				? "old-empty"
				: changed
					? `old-setup-${setupN++}`
					: "full";
		const dir = path.join(TEMP, tag);
		if (tag !== "full") {
			fs.mkdirSync(dir);
			const world = JSON.parse(fs.readFileSync(path.join(TEMP, "full/world.json"), "utf-8"));
			// As HYPERIDLE_PARITY_INBOX does for the native side.
			if (group.inbox === "none") delete world.workspace.inbox;
			if (group.inbox === "read") {
				for (const row of world.workspace.inbox) row.read_at = row.created_at;
			}
			// As HYPERIDLE_PARITY_ROWS does for the native side.
			if (group.rows) {
				const extra = JSON.parse(
					fs.readFileSync(path.join(import.meta.dirname, group.rows), "utf-8"),
				);
				for (const [table, more] of Object.entries(extra)) world.workspace[table].push(...more);
			}
			fs.writeFileSync(path.join(dir, "world.json"), JSON.stringify(world));
		}
		const { child, say } = await oldServer(dir);
		const port = await say(group.empty ? "empty" : "seeded");
		if (group.setup) await applySetup(port, group.setup);
		const address = await webApp(vite, dist, port);
		const jobs = group.looks.flatMap((look) => group.screens.map((screen) => ({ screen, look })));
		const work = async () => {
			for (let job = jobs.shift(); job; job = jobs.shift()) {
				await oldPicture(browser, address, job.screen, job.look).catch((error) =>
					fail(`old ${job.screen.name} ${job.look.look}`, error),
				);
			}
		};
		await Promise.all(Array.from({ length: 4 }, work));
		// macOS holds only 32 databases at once, and each company takes memory.
		await finish(child, dir);
	}
}

/* The native app: the real one, drawing without a window. */

async function host(dir) {
	const child = start(path.join(bin, "hyperidle-host"), [dir], {
		env: env({
			HYPERIDLE_PG_BIN: process.env.HYPERIDLE_PG_BIN,
			HYPERIDLE_RESOURCES: root,
			HYPERIDLE_BIN_DIR: bin,
		}),
		stdio: ["ignore", "pipe", "pipe"],
	});
	let log = "";
	for (const stream of [child.stdout, child.stderr]) {
		stream.on("data", (data) => (log = (log + data).slice(-4000)));
	}
	const until = Date.now() + 60000;
	while (!fs.existsSync(path.join(dir, "connection.json"))) {
		if (child.exitCode !== null || child.signalCode !== null || Date.now() > until) {
			throw new Error(`The workspace did not start:\n${log}`);
		}
		await new Promise((done) => setTimeout(done, 100));
	}
	return child;
}

/** The steps as Rune's `--script`: each waits, on the real clock, for the element it needs. */
function script(steps, look, dt) {
	let t = 0;
	const next = () => (t = Number((t + dt).toFixed(3)));
	return steps.flatMap((step) => {
		const [[verb, value]] = Object.entries(step);
		// Time for what the last step started to move; the clock is the script's own.
		const at = next();
		const keyed = { t: at, key: value, wait_s: 15 };
		if (verb === "click") return [{ ...keyed, type: "click" }];
		if (verb === "hover") return [{ ...keyed, type: "move" }];
		// Letting go of a key that is not held does nothing; the element may be scrolled away.
		if (verb === "wait") return [{ ...keyed, type: "key-up", name: "a" }];
		if (verb === "scroll" || verb === "narrowScroll") {
			if (verb === "narrowScroll" && look !== "narrow") return [];
			const [x, y, dy, dx = 0] = value;
			return [{ t: at, type: "scroll", x, y, dy, dx }];
		}
		// A press at a point, for what has no key of its own, such as a link inside a message.
		if (verb === "tap") {
			const [x, y] = value;
			return [{ t: at, type: "click", x, y }];
		}
		if (verb === "pick") return [{ ...keyed, type: "triple-click" }];
		if (verb === "pull") {
			const [from, dx, dy] = value;
			return [{ ...keyed, key: from, type: "drag", dx, dy }];
		}
		if (verb === "drag") {
			const [from, to] = value;
			return [
				{ t: at, key: from, wait_s: 15, type: "down" },
				{ t: next(), key: to, wait_s: 15, type: "move" },
				{ t: next(), key: to, wait_s: 15, type: "move" },
			];
		}
		// All at once: a step after it must not land among its letters.
		// What is picked in the Mac's folder question.
		if (verb === "folder") return [{ t: at, type: "file-dialog", path: value }];
		if (verb === "type") return [{ t: at, type: "type", text: value, every: 0 }];
		if (verb === "paste") return [{ t: at, type: "paste", text: value }];
		if (verb === "press") {
			const name = value.replace(/^Shift\+/, "");
			return Array.from({ length: step.times ?? 1 }, (_, i) => ({
				t: i ? next() : at, type: "key", name, shift: name !== value,
			}));
		}
		throw new Error(`Unknown step "${verb}"`);
	});
}

// A press cannot wait for what only changes words, so a picture that caught one of these on the
// way is taken again on the real clock (`--realtime`) so the reply has time to land.
const LOADING =
	/\b(?:(?:Starting server|Connecting to remote server)\.\.\.|(?:Checking (?:follow|requests|this device|delivery)|Loading(?: [a-z ]*)?|Searching(?: mentions)?|Opening workspace|Reconnecting|Refreshing task state|Setting up|Working)…)/;
const NATIVE_ERROR =
	/Workspace (?:unavailable|access denied)|Unexpected workspace response|Could not (?:load|open)|Unable to open/;

/** The same for the native app: it is pointed at a server of its own in front of the real one. */
async function stubbed(dir, stub, take) {
	if (!stub) return take();
	const file = path.join(dir, "connection.json");
	const real = fs.readFileSync(file, "utf-8");
	const connection = JSON.parse(real);
	const server = http.createServer((req, res) => {
		if (req.url.endsWith("/edit_workflow")) {
			if (stub === "ok") res.end(JSON.stringify({ ok: true, data: [] }));
			return;
		}
		const to = { host: "127.0.0.1", port: connection.port, method: req.method, path: req.url, headers: req.headers };
		const onward = http.request(to, (answer) => {
			res.writeHead(answer.statusCode, answer.headers);
			answer.pipe(res);
		});
		onward.on("error", () => res.destroy());
		req.pipe(onward);
	});
	await new Promise((done) => server.listen(0, "127.0.0.1", done));
	fs.writeFileSync(file, JSON.stringify({ ...connection, port: server.address().port }));
	try {
		return await take();
	} finally {
		fs.writeFileSync(file, real);
		server.closeAllConnections();
		server.close();
	}
}

/** The speech helper of a screen with `speech`: it has heard that much and listens on. No microphone. */
function helper(screen) {
	const app = "hyperidle-native";
	if (!screen.speech) return path.join(bin, app);
	const folder = path.join(TEMP, "speech");
	fs.mkdirSync(folder, { recursive: true });
	const program = path.join(folder, app);
	if (!fs.existsSync(program)) fs.copyFileSync(path.join(bin, app), program, fs.constants.COPYFILE_FICLONE);
	const file = path.join(folder, "speech-helper");
	const heard = JSON.stringify({ kind: "partial", text: screen.speech });
	fs.writeFileSync(file, `#!/bin/sh\nprintf '%s\\n' '${heard}'\ncat >/dev/null\n`, { mode: 0o755 });
	return program;
}

async function nativePicture(dir, screen, look) {
	const tree = path.join(TEMP, "tree.json");
	const outFile = picture(screen, "native", look.look);
	for (let take = 1; ; take++) {
		await stubbed(dir, screen.stub, () => nativeTake(dir, screen, look, tree, take));
		if (look.look === "keys") return nativeKeys(tree, picture(screen, "native", "keys"));
		const raw = fs.readFileSync(tree, "utf-8");
		const loading = LOADING.exec(raw);
		if (!loading) {
			const error = NATIVE_ERROR.exec(raw);
			if (error) {
				fs.rmSync(outFile, { force: true });
				throw new Error(`Native screen showed "${error[0]}"`);
			}
			const setup = raw.includes("Start talking") || raw.includes("Sign in and join") || raw.includes("Signing in…");
			if (Boolean(screen.empty) !== setup) {
				fs.rmSync(outFile, { force: true });
				throw new Error(setup ? "Landed on setup screen" : "Expected setup screen");
			}
			return;
		}
		if (take === 5) {
			fs.rmSync(outFile, { force: true });
			throw new Error(`Still shows "${loading[0]}"`);
		}
	}
}

function nativeTake(dir, screen, { look, width, height, scheme }, tree, take) {
	// A view switch is remembered in the folder all native pictures share.
	fs.rmSync(path.join(dir, "sidebar-views"), { force: true });
	// So is an unsent message, and the old browser starts each picture without one.
	fs.rmSync(path.join(dir, "thread-drafts"), { recursive: true, force: true });
	const steps = path.join(TEMP, "steps.json");
	const events = script(screen.native, look, take > 1 ? 0.25 : 1);
	const keys = look === "keys" ? nativeKeySteps(events.at(-1)?.t ?? 0) : null;
	if (keys) events.push(...keys.events);
	const last = events.at(-1)?.t ?? 0;
	const tail = take === 1 ? 2 : 0.4 * take;
	const end = { t: Number((last + tail).toFixed(3)), type: "mark", name: "end" };
	fs.writeFileSync(steps, JSON.stringify([...events, end]));
	const child = start(
		helper(screen),
		[
			"--profile",
			dir,
			"--snap",
			keys ? path.join(TEMP, "keys.png") : picture(screen, "native", look),
			"--tree",
			tree,
			...(keys ? ["--tree-at", keys.at] : []),
			"--settle",
			// A speech helper answers on the real clock.
			...(take > 1 || screen.speech || screen.mic ? ["--realtime"] : []),
			"--size",
			`${width}x${height}`,
			"--scale",
			"2",
			"--theme",
			scheme,
			"--script",
			steps,
		],
		// The old browser's clock and time zone; only a debug build reads the first.
		{ env: env({ HYPERIDLE_NOW: MOMENT, TZ: "UTC", HYPERIDLE_SNAPSHOT_MIC: String(screen.mic || "refused") }), stdio: ["ignore", "ignore", "pipe"] },
	);
	let log = "";
	child.stderr.on("data", (data) => (log = (log + data).slice(-4000)));
	return new Promise((done, stopped) => {
		const late = setTimeout(() => child.kill("SIGKILL"), 120000);
		child.once("exit", (code) => {
			clearTimeout(late);
			if (code === 0) return done();
			const why = log.split("\n").filter((line) => line && !line.startsWith("rune: "));
			stopped(new Error(why[0] ?? log.trim().split("\n")[0] ?? `exit ${code}`));
		});
	});
}

async function nativeSide() {
	let setupN = 0;
	for (const group of groupsOf(screens.filter(hasNative))) {
		const dir = group.empty
			? await profile(group.fresh ? `native-fresh-${setupN++}` : "new", true)
			: group.setup || group.inbox || group.rows || group.fresh
				? await profile(`native-setup-${setupN++}`, false, group.inbox, group.rows)
				: path.join(TEMP, "full");
		const child = await host(dir);
		const said = {};
		await runnerStandIn(dir, said);
		if (group.setup) {
			const conn = JSON.parse(fs.readFileSync(path.join(dir, "connection.json"), "utf-8"));
			await applySetup(conn.port, group.setup);
		}
		for (const look of group.looks) {
			for (const screen of group.screens) {
				said.now = device(screen);
				await nativePicture(dir, screen, look).catch((error) =>
					fail(`native ${screen.name} ${look.look}`, error),
				);
			}
		}
		await finish(child, dir);
	}
}

/* Old left, native right. */

async function together(browser) {
	const page = await browser.newPage({ deviceScaleFactor: 2 });
	for (const { look, width, height } of LOOKS) {
		await page.setViewportSize({ width: width * 2 + 16, height });
		for (const screen of screens) {
			const sides = ["old", "native"].map((side) => picture(screen, side, look));
			const images = sides.map((file) =>
				fs.existsSync(file)
					? `<img width="${width}" height="${height}" src="data:image/png;base64,${fs.readFileSync(file, "base64")}">`
					: `<p style="width:${width}px">No picture</p>`,
			);
			await page.setContent(
				`<body style="margin:0;display:flex;gap:16px;background:#f0f;font:20px sans-serif">${images.join("")}`,
			);
			await page.evaluate(() => Promise.all([...document.images].map((i) => i.decode())));
			await page.screenshot({ path: picture(screen, "", look) });
		}
	}
}

await lock();
const began = Date.now();
watchPictures(TEMP);
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP", "SIGALRM"]) {
	process.on(signal, () => clean().then(() => process.exit(130)));
}
try {
	// A picture left from an earlier run must not pass for this one's.
	for (const screen of screens) {
		for (const { look } of LOOKS) {
			for (const side of ["old", "native", ""]) fs.rmSync(picture(screen, side, look), { force: true });
		}
	}
	// Drawn on the processor with one raster thread: the graphics card rounds corners and blurs
	// a little differently from run to run.
	const browser = await launch(old, [
		"--disable-gpu",
		"--num-raster-threads=1",
		"--disable-partial-raster",
		// A sandboxed frame in a process of its own is pictured at half its size.
		"--disable-features=IsolateSandboxedIframes",
	]);
	closers.push(() => browser.close());
	await site();
	await profile("full", false);
	const sides = await Promise.allSettled([oldSide(browser), nativeSide()]);
	for (const side of sides) if (side.status === "rejected") fail("a side", side.reason.stack);
	if (only !== "keys") await together(browser);
} finally {
	await clean();
}
console.log(
	`${screens.length} screens, ${LOOKS.length} looks, ${failed} failed, ${Math.round((Date.now() - began) / 1000)}s: ${out}`,
);
// Vite and the old packages keep handles open.
process.exit(failed ? 1 : 0);
