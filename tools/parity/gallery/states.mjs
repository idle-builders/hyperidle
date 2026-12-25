// Pictures every state of the controls and marks, old beside native, light and dark, at scale 2.
// node tools/parity/gallery/states.mjs <old app> <native binary with rune/tooling> <folder>
import { execFileSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { open } from "./old.mjs";

const [old, native, out] = process.argv.slice(2);
const tmp = mkdtempSync(join(tmpdir(), "controls-"));
const size = { width: 1200, height: 4200 };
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
// state, the controls and marks it is pictured on
const STATES = [
	["rest", [...MARKS, ...NODES]],
	["hover", [...BUTTONS, ...OTHERS, "c-in", "c-select", "m-chip-button", ...NODES]],
	["pressed", [...BUTTONS.slice(0, 4), "c-tool", "c-seg", "c-chip", "c-switch", "c-link", "m-chip-button", "n-open"]],
	["focus", [...BUTTONS.filter((id) => !id.startsWith("c-off")), ...OTHERS, "c-select", "m-chip-button", "n-open", "n-pressed", "n-path", "n-more"]],
	["click", FIELDS.filter((id) => id !== "c-select")],
	["select", ["c-text"]],
];
const PAD = 6;
const { browser, page } = await open(old, size, 2);
const data = (png) => `data:image/png;base64,${png.toString("base64")}`;
const around = ({ x, y, width, height }) => ({ x: x - PAD, y: y - PAD, width: width + 2 * PAD, height: height + 2 * PAD });

const oldShot = async (scheme, state, id) => {
	await page.emulateMedia({ colorScheme: scheme });
	await page.goto("http://parity/gallery.html", { waitUntil: "networkidle" });
	await page.evaluate(() => document.fonts.ready);
	const target = page.locator(`#${id}`);
	const box = await target.boundingBox();
	const middle = [box.x + box.width / 2, box.y + box.height / 2];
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

const script = (state, key) => {
	const end = { t: 1, type: "mark", name: "end" };
	if (state === "rest") return [end];
	if (state === "focus") return [{ t: 0.1, focus_key: key }, end];
	const type = { hover: "move", pressed: "down", click: "tap", select: "triple-click" }[state];
	return [{ t: 0.1, type, key }, end];
};

// At rest one picture serves every id.
const resting = new Map();
const nativeSnap = (scheme, state, id) => {
	const [png, tree, steps] = ["shot.png", "tree.json", "steps.json"].map((f) => join(tmp, f));
	writeFileSync(steps, JSON.stringify(script(state, id)));
	execFileSync(native, ["--gallery", "--theme", scheme, "--snap", png, "--tree", tree, "--size", `${size.width}x${size.height}`, "--scale", "2", "--script", steps], { stdio: "ignore" });
	return { png: readFileSync(png), elements: JSON.parse(readFileSync(tree)).elements };
};
const nativeRun = (scheme, state, id) => {
	if (state === "rest" && !resting.has(scheme)) resting.set(scheme, nativeSnap(scheme, state, id));
	const { png, elements } = state === "rest" ? resting.get(scheme) : nativeSnap(scheme, state, id);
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

for (const scheme of ["light", "dark"]) {
	for (const [name, id] of [["rest", "controls"], ["marks", "marks"]]) {
		const shot = nativeRun(scheme, "rest", id);
		writeFileSync(join(out, `${name}-old-${scheme}.png`), await oldShot(scheme, "rest", id));
		writeFileSync(join(out, `${name}-native-${scheme}.png`), await cut(shot.png, shot.box));
	}
	for (const [state, ids] of STATES) {
		const rows = [];
		for (const id of ids) {
			const shot = nativeRun(scheme, state, id);
			rows.push([`${state} ${id}`, await oldShot(scheme, state, id), await cut(shot.png, shot.box)]);
		}
		await sheet(join(out, `${state === "rest" ? "each" : state}-${scheme}.png`), rows);
	}
}
await browser.close();
rmSync(tmp, { recursive: true });
