// The work of tools/parity/pictures.sh, which builds the programs and then starts this.
import { execFileSync, spawn } from "node:child_process";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import * as path from "node:path";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";

const [old, out, target, prefix, only] = process.argv.slice(2);
const root = path.resolve(import.meta.dirname, "../..");
const bin = path.join(target, "debug");
// Both apps are pictured as of this moment. It is years ahead, so no schedule of the demo
// company falls due while its server runs; only the browser's clock has to be told.
const MOMENT = "2030-01-07T10:00:00Z";
const LOOKS = [
	{ look: "light", width: 1440, height: 900, scheme: "light" },
	{ look: "dark", width: 1440, height: 900, scheme: "dark" },
	{ look: "narrow", width: 900, height: 800, scheme: "light" },
].filter((l) => !only || l.look === only);
const screens = JSON.parse(fs.readFileSync(path.join(import.meta.dirname, "screens.json"), "utf-8"))
	.filter((s) => s.name.startsWith(prefix));
if (!screens.length || !LOOKS.length) throw new Error(`No screen "${prefix}" or look "${only}"`);
const hasNative = (screen) => Array.isArray(screen.native);
const picture = (screen, side, look) =>
	path.join(out, [screen.name, side, look].filter(Boolean).join("-") + ".png");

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

function lock() {
	try {
		fs.mkdirSync(TEMP, { mode: 0o700 });
	} catch {
		const pid = fs.existsSync(`${TEMP}/pid`) ? Number(fs.readFileSync(`${TEMP}/pid`, "utf-8")) : 0;
		if (pid > 0) {
			try {
				process.kill(pid, 0);
				throw new Error(`Another run (process ${pid}) is taking pictures`);
			} catch (error) {
				if (error.code !== "ESRCH") throw error;
			}
		}
		fs.rmSync(TEMP, { recursive: true, force: true });
		fs.mkdirSync(TEMP, { mode: 0o700 });
	}
	fs.writeFileSync(`${TEMP}/pid`, String(process.pid));
}

async function stopOrphanPostgres() {
	for (const entry of fs.existsSync(TEMP) ? fs.readdirSync(TEMP) : []) {
		const pidFile = path.join(TEMP, entry, "postgres/postmaster.pid");
		if (!fs.existsSync(pidFile)) continue;
		const lines = fs.readFileSync(pidFile, "utf-8").split("\n");
		const pid = Number(lines[0]);
		const socket = lines[4]?.trim();
		if (pid > 0) {
			try {
				process.kill(pid, "SIGTERM");
			} catch {}
			const until = Date.now() + 5000;
			while (Date.now() < until) {
				try {
					process.kill(pid, 0);
					await new Promise((done) => setTimeout(done, 100));
				} catch {
					break;
				}
			}
			try {
				process.kill(pid, "SIGKILL");
			} catch {}
		}
		if (socket?.startsWith("/tmp/hi-pg-")) fs.rmSync(socket, { recursive: true, force: true });
	}
}

let cleaning;
function clean() {
	cleaning ??= (async () => {
		for (const close of closers.reverse()) await close().catch(() => {});
		await Promise.all(
			children.map(
				(child) =>
					new Promise((done) => {
						if (child.exitCode !== null || child.signalCode !== null) return done();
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
					}),
			),
		);
		await stopOrphanPostgres();
		fs.rmSync(TEMP, { recursive: true, force: true });
	})();
	return cleaning;
}

// Its own process group, so Ctrl-C reaches only this script, which then stops them in order.
function start(program, args, options) {
	if (cleaning) throw new Error("Stopping");
	const child = spawn(program, args, { detached: true, ...options });
	children.push(child);
	return child;
}

const env = (more) => ({ HOME: TEMP, PATH: `${path.dirname(process.execPath)}:/usr/bin:/bin`, ...more });

/** A folder holding the demo company, or with `empty`, nothing yet. */
async function profile(name, empty) {
	const dir = path.join(TEMP, name);
	fs.mkdirSync(dir, { mode: 0o700 });
	if (!empty) {
		const child = start(path.join(bin, "hyperidle-parity"), [dir, MOMENT], {
			env: env({ HYPERIDLE_PG_BIN: process.env.HYPERIDLE_PG_BIN }),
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
	return async (line) => {
		child.stdin.write(`${line}\n`);
		for (;;) {
			const { value, done } = await lines.next();
			if (done) throw new Error(`The old server stopped:\n${log}`);
			if (value.startsWith("PARITY ")) return value.slice(7);
		}
	};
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

async function oldStep(page, step) {
	const [[verb, value]] = Object.entries(step);
	if (verb === "click") await page.locator(value).first().click();
	else if (verb === "hover") await page.locator(value).first().hover();
	else if (verb === "type") await page.keyboard.type(value);
	else if (verb === "press") await page.keyboard.press(value);
	else if (verb === "wait") await page.getByText(value).first().waitFor();
	else throw new Error(`Unknown step "${verb}"`);
	await page.waitForLoadState("networkidle");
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
		await context.addInitScript((apiKey) => {
			window.__HYPERIDLE__ = { apiKey };
		}, FINN_KEY);
		// Opening a thing marks it read, which would change what the next screen shows.
		await context.route("**/api/actions/edit_*", (route) =>
			route.fulfill({ json: { ok: true, data: {} } }),
		);
		const page = await context.newPage();
		await page.goto(address + screen.address, { waitUntil: "networkidle" });
		for (const step of screen.old ?? []) await oldStep(page, step);
		await page.evaluate(() => document.fonts.ready);
		// Lets what a last answer changed be painted, and a press's look be gone.
		await page.waitForTimeout(250);
		const landed = new URL(page.url());
		const expected = new URL(screen.address, address);
		const isFailed = screen.name.startsWith("failed-");
		if (Boolean(screen.empty) !== (landed.pathname === "/start")) {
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
		if (parts.length >= 2 && landed.pathname !== expected.pathname) {
			throw new Error(`Landed on ${landed.pathname} instead of ${expected.pathname}`);
		}
		if (parts.length === 1 && !landed.pathname.startsWith(`/${parts[0]}`)) {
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
			if (!(await pane.innerText().catch(() => "")).trim()) {
				throw new Error(`Detail pane empty on ${landed.pathname}`);
			}
		}
		await page.screenshot({
			path: picture(screen, "old", look),
			animations: "disabled",
			caret: "hide",
		});
	} finally {
		await context.close();
	}
}

async function oldSide(browser) {
	const vite = await load("vite");
	const dist = await webBuild(vite);
	for (const empty of [false, true]) {
		const wanted = screens.filter((s) => Boolean(s.empty) === empty);
		if (!wanted.length) continue;
		const dir = path.join(TEMP, empty ? "old-empty" : "full");
		if (empty) {
			fs.mkdirSync(dir);
			fs.copyFileSync(path.join(TEMP, "full/world.json"), path.join(dir, "world.json"));
		}
		const say = await oldServer(dir);
		const address = await webApp(vite, dist, await say(empty ? "empty" : "seeded"));
		const jobs = LOOKS.flatMap((look) => wanted.map((screen) => ({ screen, look })));
		const work = async () => {
			for (let job = jobs.shift(); job; job = jobs.shift()) {
				await oldPicture(browser, address, job.screen, job.look).catch((error) =>
					fail(`old ${job.screen.name} ${job.look.look}`, error),
				);
			}
		};
		await Promise.all(Array.from({ length: 4 }, work));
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
		if (child.exitCode !== null || Date.now() > until) {
			throw new Error(`The workspace did not start:\n${log}`);
		}
		await new Promise((done) => setTimeout(done, 100));
	}
}

/** The steps as Rune's `--script`: each waits, on the real clock, for the element it needs. */
function script(steps, dt = 0.1) {
	let t = 0;
	return steps.map((step) => {
		const [[verb, value]] = Object.entries(step);
		// Time for what the last step started to move; the clock is the script's own.
		t = Number((t + dt).toFixed(3));
		const keyed = { t, key: value, wait_s: 15 };
		if (verb === "click") return { ...keyed, type: "click" };
		if (verb === "hover") return { ...keyed, type: "move" };
		// Letting go of a key that is not held does nothing; the element may be scrolled away.
		if (verb === "wait") return { ...keyed, type: "key-up", name: "a" };
		if (verb === "scroll") {
			const [x, y, dy] = value;
			return { t, type: "scroll", x, y, dy };
		}
		if (verb === "type") return { t, type: "type", text: value };
		if (verb === "press") return { t, type: "key", name: value };
		throw new Error(`Unknown step "${verb}"`);
	});
}

// A press cannot wait for what only changes words, so a picture that caught one of these on the
// way is taken again on the real clock (`--realtime`) so the reply has time to land.
const LOADING =
	/\b(?:(?:Starting server|Connecting to remote server)\.\.\.|(?:Checking (?:follow|requests|this device|delivery)|Loading(?: [a-z ]*)?|Searching(?: mentions)?|Opening workspace|Reconnecting|Refreshing task state|Setting up|Working)…)/;
const NATIVE_ERROR =
	/Workspace (?:unavailable|access denied)|Unexpected workspace response|Could not (?:load|open)|Unable to open/;

async function nativePicture(dir, screen, look) {
	const tree = path.join(TEMP, "tree.json");
	const outFile = picture(screen, "native", look.look);
	for (let take = 1; ; take++) {
		await nativeTake(dir, screen, look, tree, take);
		const raw = fs.readFileSync(tree, "utf-8");
		const loading = LOADING.exec(raw);
		if (!loading) {
			const error = NATIVE_ERROR.exec(raw);
			if (error) {
				fs.rmSync(outFile, { force: true });
				throw new Error(`Native screen showed "${error[0]}"`);
			}
			const setup = raw.includes("Set up your workspace");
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
	const steps = path.join(TEMP, "steps.json");
	const events = script(screen.native, take > 1 ? 0.25 : 1);
	const last = events.at(-1)?.t ?? 0;
	const tail = take === 1 ? 2 : 0.4 * take;
	const end = { t: Number((last + tail).toFixed(3)), type: "mark", name: "end" };
	fs.writeFileSync(steps, JSON.stringify([...events, end]));
	const child = start(
		path.join(bin, "hyperidle-native"),
		[
			"--profile",
			dir,
			"--snap",
			picture(screen, "native", look),
			"--tree",
			tree,
			"--settle",
			...(take > 1 ? ["--realtime"] : []),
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
		{ env: env({ HYPERIDLE_NOW: MOMENT, TZ: "UTC" }), stdio: ["ignore", "ignore", "pipe"] },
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
	for (const empty of [false, true]) {
		const wanted = screens.filter((s) => Boolean(s.empty) === empty && hasNative(s));
		if (!wanted.length) continue;
		const dir = empty ? await profile("new", true) : path.join(TEMP, "full");
		await host(dir);
		for (const look of LOOKS) {
			for (const screen of wanted) {
				await nativePicture(dir, screen, look).catch((error) =>
					fail(`native ${screen.name} ${look.look}`, error),
				);
			}
		}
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

const began = Date.now();
lock();
for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
	process.on(signal, () => clean().then(() => process.exit(130)));
}
try {
	// A picture left from an earlier run must not pass for this one's.
	for (const screen of screens) {
		for (const { look } of LOOKS) {
			for (const side of ["old", "native", ""]) fs.rmSync(picture(screen, side, look), { force: true });
		}
	}
	const { chromium } = createRequire(path.join(old, "package.json"))("@playwright/test");
	const browser = await chromium.launch({
		channel: "chrome",
		// Drawn on the processor with one raster thread: the graphics card rounds corners and
		// blurs a little differently from run to run.
		args: ["--disable-gpu", "--num-raster-threads=1", "--disable-partial-raster"],
		handleSIGINT: false,
		handleSIGTERM: false,
		handleSIGHUP: false,
	});
	closers.push(() => browser.close());
	await profile("full", false);
	const sides = await Promise.allSettled([oldSide(browser), nativeSide()]);
	for (const side of sides) if (side.status === "rejected") fail("a side", side.reason.stack);
	await together(browser);
} finally {
	await clean();
}
console.log(
	`${screens.length} screens, ${LOOKS.length} looks, ${failed} failed, ${Math.round((Date.now() - began) / 1000)}s: ${out}`,
);
// Vite and the old packages keep handles open.
process.exit(failed ? 1 : 0);
