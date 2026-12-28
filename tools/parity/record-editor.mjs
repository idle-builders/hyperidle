// Records in the real old editor what the format bar, the link box and the line under the text do
// to a document, and which button then shows pressed, into crates/editor/tests/data/steps.json:
//   node tools/parity/record-editor.mjs <old checkout>
// Cases named "bar: …", "menu: …" and "beside: …" are made anew; the rest of the file is left as it
// is. "beside: …" cases (rules, tables, the gap caret, Control+T and Control+Y) also record where
// the selection is after them, with a rule counted as a block. CASES=<file> records only the cases
// in that file into <file>.out.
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

// Around rules and tables: a rule selected, the caret where no line of text is, Control+T and
// Control+Y. A press is a real click: on a piece, or just above or below it.
const beside = (name, md, steps) => cases.push({ name: `beside: ${name}`, in: md, steps });
const press = (kind, n, where = "on", ...mods) => ["press", kind, n, where, ...mods];
const key = (k) => ["key", k];
const TABLE = "| A | B |\n| --- | --- |\n| c | d |";
const BESIDE = {
	rule: "a\n\n---\n\nb",
	first: "---\n\nab",
	last: "ab\n\n---",
	two: "a\n\n---\n\n---\n\nb",
	twofirst: "---\n\n---\n\nz",
	tablefirst: `${TABLE}\n\nz`,
	ruletable: `a\n\n---\n\n${TABLE}\n\nz`,
	tablerule: `${TABLE}\n\n---\n\nz`,
	tables: `${TABLE}\n\n${TABLE}\n\nz`,
	quote: "> a\n> \n> ---\n> \n> b\n\nc",
	quoterule: "> ---\n\nz",
	quotetwo: "> ---\n> \n> ---\n\nz",
	quotetable: `> ${TABLE.replaceAll("\n", "\n> ")}\n\nz`,
	list: "- a\n\n  ---\n\n- b",
	listrule: "- a\n\n---\n\n- b",
	mixed: "# t\n\n---\n\n```\nc\n```",
};
// Ways to hold a rule or stand where no line is.
const HOLDS = {
	rule: [[press("rule", 0)]],
	first: [[press("rule", 0)], [press("rule", 0), key("ArrowLeft")]],
	last: [[press("rule", 0)]],
	two: [[press("rule", 0)], [press("rule", 1)], [press("rule", 0, "below")]],
	twofirst: [[press("rule", 0, "below")], [press("rule", 1, "above")], [press("rule", 0), key("ArrowUp")]],
	tablefirst: [[["at", 0, 0], key("ArrowUp")]],
	ruletable: [[press("rule", 0, "below")], [press("rule", 0)]],
	tablerule: [[press("rule", 0, "above")], [press("rule", 0)], [["at", 0, 0], key("ArrowUp")]],
	tables: [[["at", 0, 0], key("ArrowUp")], [press("table", 0, "below")]],
	quote: [[press("rule", 0)]],
	quoterule: [[press("rule", 0)], [press("rule", 0), key("ArrowLeft")]],
	quotetwo: [[press("rule", 0)], [press("rule", 0, "below")]],
	quotetable: [[["at", 0, 0], key("ArrowUp")]],
	list: [[press("rule", 0)]],
	listrule: [[press("rule", 0)]],
	mixed: [[press("rule", 0)]],
};
const ACTIONS = {
	held: [],
	Backspace: [key("Backspace")],
	Delete: [key("Delete")],
	"Backspace twice": [key("Backspace"), key("Backspace")],
	"Alt+Backspace": [key("Alt+Backspace")],
	"Meta+Backspace": [key("Meta+Backspace")],
	"Control+h": [key("Control+h")],
	"Control+d": [key("Control+d")],
	typed: [["type", "x"]],
	"typed two": [["type", "xy z"]],
	"a list typed": [["type", "- x"]],
	"a rule typed": [["type", "---x"]],
	Enter: [key("Enter"), ["type", "x"]],
	"Shift+Enter": [key("Shift+Enter"), ["type", "x"]],
	"Meta+Enter": [key("Meta+Enter"), ["type", "x"]],
	Left: [key("ArrowLeft")],
	Right: [key("ArrowRight")],
	Up: [key("ArrowUp")],
	Down: [key("ArrowDown")],
	"Left Left": [key("ArrowLeft"), key("ArrowLeft")],
	"Right Right": [key("ArrowRight"), key("ArrowRight")],
	"Shift+Left": [key("Shift+ArrowLeft"), ["type", "x"]],
	"Shift+Right": [key("Shift+ArrowRight"), ["type", "x"]],
	Escape: [key("Escape")],
	Tab: [key("Tab")],
	"Shift+Tab": [key("Shift+Tab")],
	"all": [key("Meta+a"), ["type", "x"]],
	undone: [key("Backspace"), key("Meta+z")],
	"undone redone": [key("Backspace"), key("Meta+z"), key("Meta+Shift+z")],
	"typed undone": [["type", "x"], key("Meta+z")],
	"Control+t": [key("Control+t")],
	"Meta+b": [key("Meta+b"), ["type", "x"]],
	"Meta+Shift+b": [key("Meta+Shift+b")],
	"Meta+Shift+8": [key("Meta+Shift+8")],
	"Meta+Alt+2": [key("Meta+Alt+2")],
	heading: [["format", "heading"]],
	list: [["format", "list"]],
	checklist: [["format", "checklist"]],
	table: [["format", "table"]],
	quote: [["format", "quote"]],
	code: [["format", "code"]],
	bold: [["format", "bold"], ["type", "x"]],
	mention: [["format", "mention"]],
	link: [["link", "https://a.com"]],
	"slash": [["type", "/he"], ["pick", "heading"]],
	"at": [["type", "@bu"], ["pick", "@Builder"]],
	copy: [["clip", "copy"]],
	cut: [["clip", "cut"]],
	paste: [["paste", "p\n\nq"]],
	"paste a line": [["paste", "p"]],
};
// Every action on a rule between lines, on a gap before rules and on one in a quote; the common
// ones everywhere else.
const EVERY = ["rule 0", "twofirst 0", "quotetwo 1", "ruletable 0"];
const COMMON = ["held", "Backspace", "Delete", "typed", "Enter", "Left", "Right", "Up", "Down", "copy", "paste a line", "undone"];
for (const [doc, holds] of Object.entries(HOLDS)) {
	holds.forEach((hold, h) => {
		for (const [action, steps] of Object.entries(ACTIONS)) {
			if (EVERY.includes(`${doc} ${h}`) || COMMON.includes(action)) beside(`${doc} ${h} ${action}`, BESIDE[doc], [...hold, ...steps]);
		}
	});
}
// Coming to a rule or table from the text, and clicks around them.
for (const [doc, md] of Object.entries(BESIDE)) {
	const blocks = md.split("\n").length;
	for (let n = 0; n < 3 && n < blocks; n++) {
		for (const [at, dir] of [
			[0, "ArrowLeft"],
			[0, "ArrowUp"],
			[99, "ArrowRight"],
			[99, "ArrowDown"],
			[0, "Backspace"],
			[99, "Delete"],
		]) {
			beside(`${doc} from ${n} ${dir}`, md, [["at", n, at], key(dir)]);
			if (n === 0) beside(`${doc} from ${n} ${dir} again`, md, [["at", n, at], key(dir), key(dir)]);
		}
	}
	for (const [kind, count] of [["rule", 2], ["table", 2], ["quote", 1]]) {
		for (let n = 0; n < count; n++) {
			for (const where of ["on", "above", "below", "before"]) beside(`${doc} press ${where} ${kind} ${n}`, md, [press(kind, n, where)]);
		}
	}
}
// A whole block picked with ⌘.
for (const [doc, md] of [
	["para", "one\n\ntwo\n\nthree"],
	["heading", "# one\n\ntwo"],
	["list", "- a\n- b\n\nc"],
	["quote", "> a\n> \n> b\n\nc"],
	["code", "```\nab\n```\n\nc"],
	["table", `${TABLE}\n\nz`],
	["rule", "a\n\n---\n\nb"],
]) {
	const holds = doc === "table" ? [[press("p", 0, "on", "Meta")]] : [[press("p", 1, "on", "Meta")], [press("p", 0, "on", "Meta")]];
	if (doc === "rule") holds.splice(0, 2, [press("rule", 0, "on", "Meta")]);
	holds.forEach((hold, h) => {
		for (const action of ["held", "Backspace", "typed", "Enter", "Down", "copy", "heading", "undone"]) {
			beside(`meta ${doc} ${h} ${action}`, md, [...hold, ...ACTIONS[action]]);
			if (["held", "Backspace", "typed"].includes(action)) beside(`meta twice ${doc} ${h} ${action}`, md, [...hold, ...hold, ...ACTIONS[action]]);
		}
	});
}
// Drags that start or end beside a rule or table.
for (const [doc, md] of [["rule", "ab\n\n---\n\ncd"], ["ends", "---\n\nab\n\n---"], ["table", `ab\n\n${TABLE}\n\ncd`]]) {
	const ends = doc === "table"
		? [["p", 0, "on"], ["p", 0, "below"], ["table", 0, "above"], ["table", 0, "below"], ["p", 5, "on"]]
		: [["p", 0, "on"], ["p", 0, "below"], ["rule", 0, "on"], ["rule", 0, "above"], ["rule", 0, "below"], ["p", 1, "on"]];
	for (const a of ends) {
		for (const b of ends) {
			beside(`${doc} drag ${a.join(" ")} to ${b.join(" ")}`, md, [["drag", a, b]]);
		}
	}
}

// Control+T and Control+Y in text.
for (const [name, md, at] of [
	["mid", "abcd", 2], ["start", "abcd", 0], ["end", "abcd", 4], ["one", "a", 1], ["empty", "", 0], ["space", "ab cd", 2], ["space after", "ab cd", 3],
	["bold", "a**bc**d", 2], ["bold first", "**ab**cd", 2], ["italic second", "ab*cd*", 2], ["link", "a[bc](http://x.com)d", 2], ["link first", "[ab](http://x.com)cd", 2],
	["code", "`ab`cd", 2], ["code block", "```\nab\ncd\n```", 2], ["code block next", "```\nab\ncd\n```", 3], ["code block end", "```\nabcd\n```", 4],
	["break", "ab\\\ncd", 2], ["break next", "ab\\\ncd", 3], ["wide", "a😀b", 1], ["after wide", "a😀b", 2], ["accent", "éa", 2], ["punct", "a.bc", 2], ["heading", "# abcd", 2], ["cell", TABLE, 1],
]) {
	beside(`transpose ${name}`, md, [["at", 0, at], key("Control+t")]);
	beside(`transpose ${name} twice`, md, [["at", 0, at], key("Control+t"), key("Control+t")]);
	beside(`transpose ${name} undone`, md, [["at", 0, at], key("Control+t"), key("Meta+z")]);
}
beside("transpose a selection", "abcd", [["sel", 0, 1, 0, 3], key("Control+t")]);
beside("transpose then typed", "abcd", [["at", 0, 2], key("Control+t"), ["type", "x"]]);
const AB = key("Alt+Backspace"), AD = key("Alt+Delete"), MB = key("Meta+Backspace"), Y = key("Control+y");
for (const [name, md, ...steps] of [
	["word", "one two three", ["at", 0, 13], AB, Y],
	["two words back", "one two three", ["at", 0, 13], AB, AB, Y],
	["two words forward", "one two three", ["at", 0, 0], AD, AD, Y],
	["both ways", "one two three", ["at", 0, 4], AD, AB, Y],
	["Control+Alt+Backspace", "one two", ["at", 0, 7], key("Control+Alt+Backspace"), Y],
	["line", "one two", ["at", 0, 5], MB, ["at", 0, 0], Y],
	["typing ends a run", "one two three", ["at", 0, 13], AB, ["type", "x"], AB, Y],
	["moving ends a run", "one two three", ["at", 0, 13], AB, key("ArrowLeft"), AB, Y],
	["coming back ends a run", "one two three", ["at", 0, 13], AB, key("ArrowLeft"), key("ArrowRight"), AB, Y],
	["a yank ends a run", "one two three", ["at", 0, 13], AB, Y, AB, Y],
	["deleting goes on", "one two", ["at", 0, 7], AB, key("Delete"), key("Control+d"), key("Control+h"), AB, Y],
	["undo ends a run", "one two three", ["at", 0, 13], AB, key("Meta+z"), AB, Y],
	["shift ends a run", "one two three", ["at", 0, 13], AB, key("Shift+ArrowLeft"), key("ArrowRight"), AB, Y],
	["a format goes on", "one two three", ["at", 0, 13], AB, key("Meta+b"), key("Meta+b"), AB, Y],
	["transpose ends a run", "one two three", ["at", 0, 13], AB, key("Control+t"), AB, Y],
	["yanked twice", "abc def", ["at", 0, 7], AB, Y, Y],
	["over a selection", "abc def", ["at", 0, 7], AB, ["sel", 0, 0, 0, 2], Y],
	["undone", "abc def", ["at", 0, 7], AB, ["wait", 700], Y, key("Meta+z")],
	["marks of the last cut", "abc **de** f", ["at", 0, 7], AB, AB, ["at", 0, 0], Y],
	["into bold", "**bold** x def", ["at", 0, 10], AB, ["at", 0, 2], Y],
	["keeps the cut marks", "[ab](http://x.com) c", ["at", 0, 2], MB, Y],
	["keeps bold", "**ab** c", ["at", 0, 2], MB, Y],
	["keeps code", "`ab` c", ["at", 0, 2], MB, Y],
	["typing after a cut word", "**ab** c", ["at", 0, 2], AB, ["type", "x"]],
	["into code block", "```\nab cd\n```", ["at", 0, 5], AB, ["at", 0, 0], Y],
	["new lines out of code", "```\naa bb\ncc dd\n```\n\nzz", ["at", 0, 11], AB, AB, AB, ["at", 1, 2], Y],
	["lines out of code", "```\naa\nbb\n```\n\nzz", ["at", 0, 5], MB, MB, MB, ["at", 1, 2], Y],
	["after all selected", "ab", ["at", 0, 2], AB, key("Meta+a"), Y],
	["a table cell", "| ab cd |\n| --- |\n| e |", ["at", 0, 5], AB, AB, Y],
	["a break", "ab\\\ncd", ["at", 0, 3], AB, ["at", 0, 0], Y],
	["onto a rule", "ab cd\n\n---\n\nb", ["at", 0, 5], AB, press("rule", 0), Y],
	["into a gap", "---\n\nab cd", ["at", 0, 5], AB, press("rule", 0), key("ArrowLeft"), Y],
	["Control+k kills nothing", "hello world", ["at", 0, 6], key("Control+k"), Y],
	["Control+w kills nothing", "hello world", ["at", 0, 6], key("Control+w"), Y],
	["Control+u kills nothing", "hello world", ["at", 0, 6], key("Control+u"), Y],
]) {
	beside(`yank ${name}`, md, steps);
}

/** Where on the page a step's `[kind, n, where]` is. */
async function spot(page, [kind, n, where]) {
	const tag = { rule: "hr", table: "table", quote: "blockquote", p: ".tiptap :is(p, h1, h2, h3, pre)" }[kind];
	const all = page.locator(`.doc-text .tiptap ${kind === "p" ? ":is(p, h1, h2, h3, pre)" : tag}`);
	if (n >= (await all.count())) return null;
	const b = await all.nth(n).boundingBox();
	const x = where === "before" ? b.x - 4 : b.x + Math.min(100, b.width / 2);
	const y = where === "above" ? b.y - 3 : where === "below" ? b.y + b.height + 3 : b.y + Math.min(b.height / 2, 15);
	return [x, y];
}

/** The selection, with blocks of text and rules counted together. */
const selected = (page) =>
	page.evaluate(() => {
		const { doc, selection: s } = document.querySelector(".doc-text .tiptap").editor.state;
		const leaves = [];
		doc.descendants((n, pos) => {
			if (n.isTextblock || n.type.name === "horizontalRule") leaves.push({ pos, end: pos + n.nodeSize, rule: !n.isTextblock });
		});
		const before = (p) => leaves.filter((l) => l.pos < p).length;
		const at = (p) => {
			const i = leaves.findIndex((l) => !l.rule && p > l.pos && p < l.end);
			return [i, i < 0 ? p : [...doc.textBetween(leaves[i].pos + 1, p, "", "\n")].length];
		};
		const kind = s.toJSON().type;
		if (kind === "node") return ["node", s.node.type.name, before(s.from)];
		if (kind === "gapcursor") return ["gap", before(s.from), s.$from.depth];
		if (kind === "all") return ["all"];
		if (kind === "cell") return ["cells", before(s.$anchorCell.pos), before(s.$headCell.pos)];
		return ["text", at(s.anchor), at(s.head)];
	});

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
				if (node.isTextblock && seen++ === n) {
					const text = node.textBetween(0, node.content.size, "", "\n");
					found = pos + 1 + [...text].slice(0, chars).join("").length;
				}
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

let pressed = 0;

async function run(page, [verb, ...args], one) {
	const bar = page.locator(".fmt--floating");
	const named = (name) =>
		bar.getByRole("button", { name: name[0].toUpperCase() + name.slice(1), exact: true });
	if (verb === "at" || verb === "sel") {
		const from = await place(page, args[0], args[1]);
		if (from === undefined) return false;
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
	else if (verb === "press") {
		const [kind, n, where, ...mods] = args;
		const at = await spot(page, [kind, n, where]);
		if (!at) return false;
		// So that this is not a double click.
		await page.waitForTimeout(Math.max(0, pressed + 550 - Date.now()));
		for (const m of mods) await page.keyboard.down(m);
		await page.mouse.click(at[0], at[1]);
		for (const m of mods) await page.keyboard.up(m);
		pressed = Date.now();
	} else if (verb === "drag") {
		const from = await spot(page, args[0]);
		const to = await spot(page, args[1]);
		if (!from || !to) return false;
		await page.waitForTimeout(Math.max(0, pressed + 550 - Date.now()));
		await page.mouse.move(...from);
		await page.mouse.down();
		await page.mouse.move(to[0] + 30, to[1], { steps: 5 });
		await page.mouse.up();
		pressed = Date.now();
	} else if (verb === "clip" || verb === "paste") {
		// Never the Mac's clipboard: an event of its own with its own data.
		const copied = await page.evaluate(
			([type, text]) => {
				const data = new DataTransfer();
				if (text !== null) data.setData("text/plain", text);
				const view = document.querySelector(".doc-text .tiptap");
				view.dispatchEvent(new ClipboardEvent(type, { clipboardData: data, bubbles: true, cancelable: true }));
				return [data.getData("text/plain"), data.getData("text/html")];
			},
			verb === "paste" ? ["paste", args[0]] : [args[0], null],
		);
		if (verb === "clip") one.copied = copied;
	} else throw new Error(verb);
	await frames(page);
}

const own = process.env.CASES;
const list = own ? JSON.parse(fs.readFileSync(own, "utf-8")) : cases;
const dropped = new Set();
await withOldEditor(old, async (page) => {
	for (const [n, one] of list.entries()) {
		if (n % 200 === 0) console.log(`${n} of ${list.length}`);
		await page.mouse.move(0, 0);
		// The kill ring is the whole page's: a case that asks for it starts from a known word.
		if (own) {
			await open(page, "zz");
			await frames(page);
			await run(page, ["at", 0, 2], one);
			await run(page, ["key", "Alt+Backspace"], one);
		}
		await open(page, one.in);
		await frames(page);
		// Focusing by command alone can swallow the first arrow to the start in Chrome.
		if (own && one.steps[0]?.[0] === "at") {
			const pos = await place(page, ...one.steps[0].slice(1));
			if (pos !== undefined) {
				const { left, top, bottom } = await page.evaluate(
					(pos) => document.querySelector(".doc-text .tiptap").editor.view.coordsAtPos(pos), pos,
				);
				await page.mouse.click(left, (top + bottom) / 2);
			}
		}
		for (const step of one.steps) if ((await run(page, step, one)) === false) dropped.add(one);
		await page.waitForTimeout(20);
		if (dropped.has(one)) continue;
		if (own || one.name.startsWith("beside: ")) one.sel = await selected(page);
		const read = await page.evaluate(() => ({
			out: document.querySelector(".doc-text .tiptap").editor.storage.markdown.getMarkdown(),
			pressed:
				document.querySelector(".fmt--floating [aria-pressed=true]")?.textContent.toLowerCase() ??
				null,
		}));
		Object.assign(one, read);
	}
});

const made = list.filter((c) => !dropped.has(c));
const kept = own ? [] : JSON.parse(fs.readFileSync(file, "utf-8")).filter((c) => !/^(bar|menu|beside): /.test(c.name));
fs.writeFileSync(own ? `${own}.out` : file, `${JSON.stringify([...kept, ...made], null, 1)}\n`);
console.log(`${made.length} cases, ${dropped.size} without the piece to press`);
