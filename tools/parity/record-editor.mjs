// Records in the real old editor what the format bar, the link box and the line under the text do
// to a document, and which button then shows pressed, into crates/editor/tests/data/steps.json:
//   node tools/parity/record-editor.mjs <old checkout>
// Cases named "bar: …" and "menu: …" are made anew; the rest of the file is left as it is.
import * as fs from "node:fs";
import * as path from "node:path";
import { open, withOldEditor } from "./old-editor.mjs";

const file = path.resolve(import.meta.dirname, "../../crates/editor/tests/data/steps.json");
const old = path.resolve(process.argv[2]);

// Documents, and a caret or selection in each, as `[block, character]`.
const DOCS = {
	empty: ["", [0, 0]],
	word: ["hello world", [0, 5]],
	start: ["hello world", [0, 0]],
	end: ["hello world", [0, 11]],
	select: ["hello world", [0, 0], [0, 5]],
	blocks: ["one\n\ntwo\n\nthree", [0, 1], [1, 2]],
	list: ["- a\n- b\n- c", [1, 1]],
	listwide: ["- a\n- b\n\nafter", [0, 0], [2, 3]],
	listsel: ["- a\n- b\n- c", [0, 1], [1, 0]],
	nested: ["- a\n  - b\n- c", [1, 1]],
	ordered: ["1. a\n2. b", [0, 1]],
	task: ["- [ ] a\n- [x] b", [1, 1]],
	quote: ["> q\n> \n> r\n\nafter", [0, 1]],
	quotesel: ["> qq\n\nafter", [0, 1], [1, 2]],
	code: ["```\nab\n```", [0, 1]],
	codesel: ["text\n\n```\nab\n```", [0, 2], [1, 1]],
	table: ["| A | B |\n| --- | --- |\n| c | d |", [2, 1]],
	tablehead: ["| A | B |\n| --- | --- |\n| c | d |", [0, 1]],
	heading: ["## Title", [0, 2]],
	heading1: ["# Title", [0, 2]],
	bold: ["a **bold** b", [0, 4]],
	link: ["a [link](https://x.com) b", [0, 4]],
	inline: ["a `code` b", [0, 4]],
	mixed: ["a **bo***ld* b", [0, 2], [0, 6]],
	quotelist: ["> - a\n> - b", [1, 1]],
	listquote: ["- a\n\n  > q\n- b", [1, 1]],
	mixedheading: ["## one\n\ntwo", [0, 1], [1, 2]],
	headinglist: ["## one\n\n- two", [0, 1], [1, 2]],
	fromstart: ["one\n\ntwo\n\nthree", [0, 0], [1, 2]],
	toend: ["one\n\ntwo\n\nthree", [0, 1], [1, 3]],
	outofquote: ["> q\n\nafter", [0, 0], [1, 5]],
	intoquote: ["before\n\n> q", [0, 2], [1, 1]],
	cells: ["| A | B |\n| --- | --- |\n| c | d |", [2, 0], [3, 1]],
	items: ["- a\n- bb\n- c", [0, 0], [1, 1]],
};
const BUTTONS = ["heading", "list", "checklist", "table", "quote", "code", "bold", "italic", "mention"];

const at = (doc) =>
	DOCS[doc].length > 2 ? [["sel", ...DOCS[doc][1], ...DOCS[doc][2]]] : [["at", ...DOCS[doc][1]]];
const cases = [];
const add = (name, doc, steps) => cases.push({ name: `bar: ${name}`, in: DOCS[doc][0], steps });

for (const doc of Object.keys(DOCS)) {
	add(`pressed in ${doc}`, doc, at(doc));
	for (const button of BUTTONS) add(`${button} in ${doc}`, doc, [...at(doc), ["format", button]]);
}
for (const doc of ["empty", "word", "select", "blocks", "list", "task", "quote", "code", "table"]) {
	for (const button of BUTTONS.slice(0, 8)) {
		add(`${button} twice in ${doc}`, doc, [...at(doc), ["format", button], ["format", button]]);
	}
}
for (const [first, then] of [
	["list", "checklist"],
	["checklist", "list"],
	["heading", "list"],
	["list", "heading"],
	["quote", "list"],
	["list", "quote"],
	["code", "heading"],
	["heading", "code"],
	["table", "bold"],
	["bold", "italic"],
]) {
	add(`${first} then ${then}`, "word", [...at("word"), ["format", first], ["format", then]]);
	add(`${first} then ${then}, selected`, "blocks", [...at("blocks"), ["format", first], ["format", then]]);
}
for (const button of BUTTONS.slice(0, 8)) {
	add(`${button} then typed`, "end", [...at("end"), ["format", button], ["type", "x"]]);
	add(`${button} then caret moved`, "end", [...at("end"), ["format", button], ["at", 0, 2]]);
	add(`${button} then undo`, "word", [...at("word"), ["format", button], ["key", "Meta+z"]]);
	add(`${button} typed and undone`, "empty", [["format", button], ["type", "x"], ["key", "Meta+z"]]);
	add(`${button} on all`, "blocks", [["select_all"], ["format", button]]);
}
add("pressed with all selected", "list", [["select_all"]]);
add("pressed on all of a table", "table", [["select_all"]]);
add("mention after a space", "word", [["at", 0, 6], ["format", "mention"]]);
add("mention then typed", "word", [["at", 0, 5], ["format", "mention"], ["type", "bo"]]);
add("mention twice", "empty", [["format", "mention"], ["format", "mention"]]);

for (const href of [
	"https://a.com",
	"  https://a.com  ",
	"example.com",
	"not a url",
	"foo",
	"mailto:a@b.co",
	"tel:123",
	"/knowledge/x",
	"javascript:alert(1)",
	"JavaScript:alert(1)",
	"data:text/html,x",
	"ws://x",
	"x1:y",
	"a+b:c",
	"1:2",
	"  ",
]) {
	const name = JSON.stringify(href);
	for (const doc of ["empty", "end", "word", "select"]) {
		add(`link ${name} in ${doc}`, doc, [...at(doc), ["link", href]]);
	}
}
for (const doc of ["blocks", "code", "codesel", "inline", "bold", "link", "table", "heading", "list"]) {
	add(`link in ${doc}`, doc, [...at(doc), ["link", "https://a.com"]]);
}
add("link then typed", "end", [...at("end"), ["link", "https://a.com"], ["type", "x y"]]);
add("link then undo", "select", [...at("select"), ["link", "https://a.com"], ["key", "Meta+z"]]);
add("link on all", "blocks", [["select_all"], ["link", "https://a.com"]]);

for (const doc of ["empty", "word", "blocks", "list", "nested", "quote", "code", "table", "heading"]) {
	add(`line under ${doc}`, doc, [["line"]]);
	add(`line under ${doc}, then typed`, doc, [["line"], ["type", "new"]]);
	add(`line under ${doc} twice`, doc, [["line"], ["line"], ["type", "new"]]);
}
add("line under an emptied end", "word", [["at", 0, 11], ["key", "Enter"], ["line"], ["type", "z"]]);
add("line undone", "word", [["line"], ["key", "Meta+z"], ["type", "z"]]);

// What the `/` menu and the `@` picker write. `pick` presses a row; a `wait` ends the undo step.
const menu = (name, doc, steps) =>
	cases.push({ name: `menu: ${name}`, in: DOCS[doc][0], steps: [...at(doc), ...steps] });
const BLOCKS = BUTTONS.slice(0, 6);
const UNDO = ["key", "Meta+z"];
const WAIT = ["wait", 700];
const slash = (block) => [["type", `/${block.slice(0, 2)}`], ["pick", block]];
DOCS.before = ["hello", [0, 0]];
DOCS.cell = ["| A | B |\n| --- | --- |\n| c | d |", [2, 0]];
DOCS.second = ["ab\n\ncd", [1, 0]];
for (const block of BLOCKS) {
	for (const doc of ["empty", "before", "cell", "second"]) menu(`${block} in ${doc}`, doc, slash(block));
	menu(`${block} undone at once`, "empty", [...slash(block), UNDO]);
	menu(`${block} undone in steps`, "empty", [["type", `/${block}`], WAIT, ["pick", block], UNDO]);
	menu(`${block} undone twice`, "second", [["type", `/${block}`], WAIT, ["pick", block], UNDO, UNDO]);
	menu(`${block} then typed`, "before", [...slash(block), ["type", "x"]]);
}
for (const [doc, block] of [
	["heading", "heading"],
	["heading", "list"],
	["list", "list"],
	["list", "checklist"],
	["list", "heading"],
	["task", "checklist"],
	["quote", "quote"],
	["quote", "list"],
	["code", "code"],
	["code", "heading"],
	["nested", "quote"],
	["table", "table"],
]) {
	menu(`${block} in ${doc} at its start`, doc, [["at", 0, 0], ...slash(block)]);
	menu(`${block} in ${doc} at its start, undone`, doc, [["at", 0, 0], ["type", `/${block}`], WAIT, ["pick", block], UNDO]);
}
const name = (who) => [["type", "@"], ["pick", `@${who}`]];
for (const doc of ["empty", "heading", "list", "cell", "quote", "code", "bold"]) {
	menu(`a name in ${doc}`, doc, [["at", 0, 0], ...name("Builder")]);
}
menu("a name after a word", "end", [["type", " @may"], ["pick", "@Maya Chen"]]);
menu("a name of two words", "end", [["type", " @Maya Ch"], ["pick", "@Maya Chen"]]);
menu("a name inside bold", "bold", [["at", 0, 6], ["type", " @bu"], ["pick", "@Builder"]]);
menu("a name after a link", "link", [["at", 0, 9], ["type", " @bu"], ["pick", "@Builder"]]);
menu("a name in inline code", "inline", [["at", 0, 5], ["type", " @bu"], ["pick", "@Builder"]]);
menu("a name in code on its own line", "code", [["at", 0, 2], ["key", "Enter"], ["type", "@bu"], ["pick", "@Builder"]]);
menu("a name then typed", "empty", [...name("Designer"), ["type", "look"]]);
menu("a name undone at once", "end", [["type", " @bu"], ["pick", "@Builder"], UNDO]);
menu("a name undone", "end", [["type", " "], WAIT, ["type", "@bu"], WAIT, ["pick", "@Builder"], UNDO]);
menu("a name undone twice", "end", [["type", " "], WAIT, ["type", "@bu"], WAIT, ["pick", "@Builder"], UNDO, UNDO]);
menu("a name in the middle", "word", [["at", 0, 6], ["type", "@gr"], ["pick", "@Growth"]]);

const frames = (page) =>
	page.evaluate(
		() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(() => done()))),
	);

/** The editor position of character `chars` of the `n`th block that holds text. */
const place = (page, n, chars) =>
	page.evaluate(
		([n, chars]) => {
			const editor = document.querySelector(".doc-text .tiptap").editor;
			let seen = 0;
			let found;
			editor.state.doc.descendants((node, pos) => {
				if (node.isTextblock && seen++ === n) found = pos + 1 + Math.min(chars, node.content.size);
				return found === undefined;
			});
			return found;
		},
		[n, chars],
	);

const select = (page, from, to) =>
	page.evaluate(
		([from, to]) => {
			const editor = document.querySelector(".doc-text .tiptap").editor;
			editor.view.focus();
			editor.commands.setTextSelection({ from, to });
		},
		[from, to],
	);

async function run(page, [verb, ...args]) {
	const bar = page.locator(".fmt--floating");
	const named = (name) =>
		bar.getByRole("button", { name: name[0].toUpperCase() + name.slice(1), exact: true });
	if (verb === "at" || verb === "sel") {
		const from = await place(page, args[0], args[1]);
		await select(page, from, verb === "at" ? from : await place(page, args[2], args[3]));
	} else if (verb === "type") await page.keyboard.type(args[0]);
	else if (verb === "key") await page.keyboard.press(args[0]);
	else if (verb === "select_all") {
		await page.evaluate(() => document.querySelector(".doc-text .tiptap").editor.view.focus());
		await page.keyboard.press("Meta+a");
	} else if (verb === "format") await named(args[0]).click();
	else if (verb === "link") {
		await named("link").click();
		await page.locator(".doc-link-box").fill(args[0]);
		await page.locator(".doc-link-box").press("Enter");
	} else if (verb === "wait") await page.waitForTimeout(args[0]);
	else if (verb === "pick") {
		const rows = page.locator(".doc-menu [role=option]");
		const label = args[0].startsWith("@") ? args[0].slice(1) : args[0][0].toUpperCase() + args[0].slice(1);
		await rows.filter({ has: page.locator(".picker-name", { hasText: new RegExp(`^${label}$`) }) }).click();
	} else if (verb === "line") await page.locator(".blk-empty").click();
	else throw new Error(verb);
	await frames(page);
}

await withOldEditor(old, async (page) => {
	for (const one of cases) {
		await open(page, one.in);
		await frames(page);
		for (const step of one.steps) await run(page, step);
		await page.waitForTimeout(20);
		const read = await page.evaluate(() => ({
			out: document.querySelector(".doc-text .tiptap").editor.storage.markdown.getMarkdown(),
			pressed:
				document.querySelector(".fmt--floating [aria-pressed=true]")?.textContent.toLowerCase() ??
				null,
		}));
		Object.assign(one, read);
	}
});

const kept = JSON.parse(fs.readFileSync(file, "utf-8")).filter((c) => !/^(bar|menu): /.test(c.name));
fs.writeFileSync(file, `${JSON.stringify([...kept, ...cases], null, 1)}\n`);
console.log(`${cases.length} cases`);
