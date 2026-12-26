// Pictures every state of the controls and marks, old beside native, light and dark, at scale 2.
// node tools/parity/gallery/states.mjs <old app> <native binary with rune/tooling> <folder> [id prefix]
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { open } from "./old.mjs";

const [old, native, out, only = ""] = process.argv.slice(2);
const tmp = mkdtempSync(join(tmpdir(), "controls-"));
// A native window is at most 8192 pt tall, less than the whole gallery: the surfaces, at its end, are scrolled to.
const size = { width: 1200, height: 8000 };
const BUTTONS = ["c-btn-plain", "c-btn-accent", "c-btn-huddle", "c-btn-leave", "c-off-plain", "c-off-accent", "c-small", "c-small-accent", "c-composer", "c-record", "c-record-on", "c-row-btn", "c-change"];
const OTHERS = ["c-tool", "c-tool-on", "c-seg", "c-seg-on", "c-chip", "c-chip-on", "c-switch", "c-switch-on", "c-link"];
const FIELDS = ["c-in", "c-in-filled", "c-time", "c-select", "c-grow-one", "c-grow"];
const NODES = ["n-open", "n-running", "n-need", "n-head", "n-done", "n-stopped", "n-path", "n-pressed", "n-more"];
const MARKS = [
	...["input", "review", "row", "att", "inside-input", "inside-review"].map((n) => `m-need-${n}`),
	...["heading", "list", "checklist", "table", "quote", "code", "bold", "italic", "link", "mention"].map((n) => `m-${n}`),
	...["chevron", "bubble", "team", "document", "archive", "bell", "thing-document", "thing-app", "thing-question", "thing-review", "wait"].map((n) => `m-${n}`),
	...["meta", "chip", "chip-flag", "chip-quiet", "chip-app", "chip-button"].map((n) => `m-${n}`),
	...["26", "22", "40"].flatMap((side) => ["person", "claude", "codex", "other"].map((face) => `m-${face}-${side}`)),
	...["m-dot", "m-dot-live", "m-dot-wait", "m-dot-done"],
];
// What floats, each with its patch of page.
const SURFACES = ["menu", "for", "dialog", "dialog-problem", "reject", "reject-filled", "picker", "picker-inline", "pal", "notes", "pop", "icons", "link", "hint", "hint-skip", "failed", "failed-tried"].map((n) => `s-${n}`);
// Formatted text, messages, cards, the loop and made things.
const CONTENT = ["rich", "rich-narrow", "rich-long", "msg", "msg-plain", "msg-narrow", "event", "card", "card-answered", "card-narrow", "reviews", "reviews-narrow", "session", "loop", "loop-closes", "loop-review", "made", "made-narrow", "pane", "pane-failed"].map((n) => `c-${n}`);
const PRESSABLE = ["c-said-name", "c-said-avatar", "c-opt-a", "c-opt-b", "c-done-a", "c-done-b", "c-app", "c-made-doc", "c-look"];
// state, the stage, and what in it is pointed at or focused
const ON_SURFACES = [
	["hover", [["s-menu", "s-team-1"], ["s-dialog", "s-quiet"], ["s-dialog", "dialog-done"], ["s-picker", "s-who-0"], ["s-failed", "failed-retry"], ["s-hint-skip", "s-hint-skip-it"]]],
	["focus", [["s-menu", "s-team-0"], ["s-menu", "s-team-1"], ["s-dialog", "s-quiet"], ["s-picker", "s-who-1"], ["s-failed", "failed-retry"], ["s-hint-skip", "s-hint-skip-it"]]],
	["click", [["s-dialog", "s-dialog-where"], ["s-reject", "reject-reason"], ["s-link", "s-link-field"]]],
];
// state, the controls and marks it is pictured on
const STATES = [
	["rest", [...MARKS, ...NODES, ...CONTENT]],
	["hover", [...BUTTONS, ...OTHERS, "c-in", "c-select", "m-chip-button", ...NODES, ...PRESSABLE]],
	["pressed", [...BUTTONS.slice(0, 4), "c-tool", "c-seg", "c-chip", "c-switch", "c-link", "m-chip-button", "n-open", "c-said-name", "c-opt-a", "c-app", "c-made-doc", "c-look"]],
	["focus", [...BUTTONS.filter((id) => !id.startsWith("c-off")), ...OTHERS, "c-select", "m-chip-button", "n-open", "n-pressed", "n-path", "n-more", ...PRESSABLE.filter((id) => !id.startsWith("c-done") && id !== "c-said-avatar")]],
	["click", FIELDS.filter((id) => id !== "c-select")],
	["select", ["c-text"]],
];
const PAD = 6;
const { browser, page } = await open(old, { ...size, height: 16000 }, 2); // a browser's window holds it whole
const media = await page.context().newCDPSession(page);
const data = (png) => `data:image/png;base64,${png.toString("base64")}`;
const around = ({ x, y, width, height }) => ({ x: x - PAD, y: y - PAD, width: width + 2 * PAD, height: height + 2 * PAD });

// `on` is what in the pictured box the state is about, when it is not the box itself.
const oldShot = async (scheme, state, id, on = id, solid = false) => {
	await page.emulateMedia({ colorScheme: scheme });
	await media.send("Emulation.setEmulatedMedia", {
		features: [{ name: "prefers-color-scheme", value: scheme }, { name: "prefers-reduced-transparency", value: solid ? "reduce" : "no-preference" }],
	});
	await page.goto("http://parity/gallery.html", { waitUntil: "networkidle" });
	await page.evaluate(() => document.fonts.ready);
	const box = await page.locator(`#${id}`).boundingBox();
	const target = page.locator(`#${on}`);
	const at = await target.boundingBox();
	const middle = [at.x + at.width / 2, at.y + at.height / 2];
	if (state === "hover") await page.mouse.move(...middle);
	if (state === "pressed") {
		await page.mouse.move(...middle);
		await page.mouse.down();
	}
	if (state === "focus") await target.evaluate((e) => e.focus({ focusVisible: true }));
	if (state === "click") await page.mouse.click(...middle);
	if (state === "select") await page.mouse.click(...middle, { clickCount: 3 });
	await page.waitForTimeout(250);
	const png = await page.screenshot({ clip: around(box), caret: "hide" });
	if (state === "pressed") await page.mouse.up();
	return png;
};

const script = (state, key, down) => {
	const scroll = down ? [{ t: 0.05, type: "wheel", x: 10, y: 10, dy: -down }] : [];
	const end = { t: 1, type: "mark", name: "end" };
	if (state === "rest") return [...scroll, end];
	if (state === "focus") return [...scroll, { t: 0.1, focus_key: key }, end];
	const type = { hover: "move", pressed: "down", click: "tap", select: "triple-click" }[state];
	return [...scroll, { t: 0.1, type, key }, end];
};

// At rest one picture serves every id.
const resting = new Map();
const nativeSnap = (scheme, state, id, solid, down) => {
	const [png, tree, steps] = ["shot.png", "tree.json", "steps.json"].map((f) => join(tmp, f));
	writeFileSync(steps, JSON.stringify(script(state, id, down)));
	execFileSync(native, ["--gallery", "--theme", scheme, "--snap", png, "--tree", tree, "--size", `${size.width}x${size.height}`, "--scale", "2", "--script", steps, ...(solid ? ["--prefer", "reduce-transparency"] : [])], { stdio: "ignore" });
	return { png: readFileSync(png), elements: JSON.parse(readFileSync(tree)).elements };
};
// Where everything is before any scrolling, to reach what lies below the window.
const places = new Map();
const scrollFor = (scheme, id) => {
	if (!places.has(scheme)) places.set(scheme, nativeSnap(scheme, "rest", id, false, 0).elements);
	const found = places.get(scheme).find((e) => e.path.split("/").at(-1) === id);
	if (!found) throw new Error(`the native gallery has no ${id}`);
	const [, y, , height] = found.rect;
	if (y + height + PAD <= size.height) return 0;
	const band = Math.max(0, Math.floor((y - 100) / 4000) * 4000);
	return y + height + PAD <= band + size.height ? band : Math.round(y - 100);
};
const nativeRun = (scheme, state, id, on = id, solid = false) => {
	const down = scrollFor(scheme, id);
	const kept = `${scheme} ${solid} ${down}`;
	if (state === "rest" && !resting.has(kept)) resting.set(kept, nativeSnap(scheme, state, on, solid, down));
	const { png, elements } = state === "rest" ? resting.get(kept) : nativeSnap(scheme, state, on, solid, down);
	const found = elements.find((e) => e.path.split("/").at(-1) === id);
	if (!found) throw new Error(`the native gallery has no ${id}`);
	const [x, y, width, height] = found.rect;
	return { png, box: { x, y, width, height } };
};

// Cuts a picture to a box, in the browser.
const cutter = await browser.newPage({ viewport: size, deviceScaleFactor: 2 });
let shown;
const cut = async (png, box) => {
	if (png !== shown) await cutter.setContent(`<body style="margin:0"><img style="display:block;width:${size.width}px" src="${data(png)}">`);
	shown = png;
	return cutter.screenshot({ clip: around(box), fullPage: true });
};
const sheet = async (file, rows) => {
	shown = undefined;
	await cutter.setContent(
		`<body style="margin:0;padding:8px;background:#888;font:12px monospace"><table>${rows
			.map(([words, a, b]) => `<tr><td>${words}</td><td>${[a, b].map((p) => `<img style="zoom:0.5;vertical-align:top" src="${data(p)}">`).join("</td><td>")}</td></tr>`)
			.join("")}</table>`,
	);
	await cutter.evaluate(() => Promise.all([...document.images].map((i) => i.decode())));
	await cutter.locator("table").screenshot({ path: file });
};

const wanted = (id) => id.startsWith(only);
for (const scheme of ["light", "dark"]) {
	for (const [name, id] of [["rest", "controls"], ["marks", "marks"]].filter(([, id]) => wanted(id))) {
		const shot = nativeRun(scheme, "rest", id);
		writeFileSync(join(out, `${name}-old-${scheme}.png`), await oldShot(scheme, "rest", id));
		writeFileSync(join(out, `${name}-native-${scheme}.png`), await cut(shot.png, shot.box));
	}
	for (const [state, ids] of STATES) {
		const rows = [];
		for (const id of ids.filter(wanted)) {
			const shot = nativeRun(scheme, state, id);
			rows.push([`${state} ${id}`, await oldShot(scheme, state, id), await cut(shot.png, shot.box)]);
		}
		if (rows.length) await sheet(join(out, `${state === "rest" ? "each" : state}-${scheme}.png`), rows);
	}
	for (const [name, solid] of [["surfaces", false], ["surfaces-solid", true]]) {
		const rows = [];
		for (const id of SURFACES.filter(wanted)) {
			const shot = nativeRun(scheme, "rest", id, id, solid);
			rows.push([id, await oldShot(scheme, "rest", id, id, solid), await cut(shot.png, shot.box)]);
		}
		if (rows.length) await sheet(join(out, `${name}-${scheme}.png`), rows);
	}
	for (const [state, pairs] of ON_SURFACES) {
		const rows = [];
		for (const [id, on] of pairs.filter(([id]) => wanted(id))) {
			const shot = nativeRun(scheme, state, id, on);
			rows.push([`${state} ${on}`, await oldShot(scheme, state, id, on), await cut(shot.png, shot.box)]);
		}
		if (rows.length) await sheet(join(out, `surfaces-${state}-${scheme}.png`), rows);
	}
}
await browser.close();
rmSync(tmp, { recursive: true });
