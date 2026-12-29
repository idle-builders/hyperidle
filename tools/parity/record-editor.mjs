// Records in the real old editor what the format bar, the link box and the line under the text do
// to a document, and which button then shows pressed, into crates/editor/tests/data/steps.json:
//   node tools/parity/record-editor.mjs <old checkout>
// Cases named "bar: …", "menu: …", "beside: …", "text: …" and "cells: …" are made anew; the rest of
// the file is left as it is. "beside: …" cases (rules, tables, the gap caret, Control+T and Control+Y) also record where
// the selection is after them, with a rule counted as a block, as do the "text: …" ones. CASES=<file> records only the cases
// in that file into <file>.out, each only up to where the focus leaves the text.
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

// Ordinary edits that once differed, one short case for each cause. "keys …" move the caret as the
// Mac does, which only the window can run.
const text = (name, md, ...steps) => cases.push({ name: `text: ${name}`, in: md, steps });

// Backspace in an empty code block: the list before it takes it before the block itself does.
const emptyCode = "- ab\n- see now\n\n```\n\n```\n\n- v2\n- x";
const back = ["key", "Backspace"];
text("back in empty code after a list", emptyCode, ["at", 2, 99], back);
text("back twice in empty code after a list", emptyCode, ["at", 2, 99], back, back);
text("back and type in empty code after a list", emptyCode, ["at", 2, 99], back, ["type", "q"]);
text("back in a last empty code after a list", "- ab\n\n```\n\n```", ["at", 1, 99], back, back);
const UP = "ArrowUp", LEFT = "Meta+Shift+ArrowLeft";
const LINES = "one two three\n\nfour five six";
text("Return twice leaves a nested list one level up", "- a\n  - b", ["at", 1, 1], key("Enter"), key("Enter"), ["type", "x"]);
text("Backspace at an item's start lifts it", "- a\n- b", ["at", 1, 0], key("Backspace"), ["type", "x"]);
text("Tab sinks an item with what is under it", "- a\n- b\n  - c", ["at", 1, 0], key("Tab"));
text("Delete at a line's end takes in the list after it", "a\n\n- b", ["at", 0, 1], key("Delete"), ["type", "x"]);
text("Checklist on a quoted line", "> a", ["at", 0, 1], ["format", "checklist"]);
text("an address typed is linked", "", ["at", 0, 0], ["type", "go http://x.com now"]);
text("words end where the Mac's do", "don't 3.14 hello, world", ["at", 0, 99], key("Alt+Backspace"), key("Alt+Backspace"));
text("undo keeps the list a shortcut made", "", ["at", 0, 0], ["type", "- ab"], key("Meta+z"));
text("undo of Return in a heading", "## ab", ["at", 0, 1], key("Enter"), key("Meta+z"));
text("a line break takes no marks", "**bold**", ["at", 0, 3], key("Shift+Enter"), ["type", "x"]);
text("Return over a selection from a heading", ">\n\n### é\n\nalpha done!", ["sel", 1, 1, 0, 0], key("Enter"));
text("loading leaves a caret where the old one did", "http://x.com\n\né\n\nnaïve", ["at", 2, 3]);
text("List on a code block", "```\n  ind\nx\n```", ["at", 0, 2], ["format", "list"]);
text("Delete at the end of a heading before code", "the plan\n\n```\n\n```", ["at", 1, 99], ["format", "heading"], key("Delete"));
text("⌥⌫ at an item's start", "- [ ] ok\n  - go\n- [x] beta", ["at", 2, 0], key("Alt+Backspace"));
text("⌥⌦ in a numbered item", "the plan\n\n> 1. a **bold** b\n> 2. two\n> 3. a.b", ["at", 3, 1], key("Alt+Delete"));
text("Code over quoted lists", "> - [x] the plan\n>   - go\n> - [ ] done!\n\n1. hello world", ["sel", 2, 3, 1, 99], ["format", "code"]);
text("⌘⌫ over a selection", "1. beta beta\n2. (see) beta\n\ndone!\n\n- v2", ["sel", 1, 0, 3, 0], key("Meta+Backspace"));
text("undo of a Backspace", "1. an *it* end", ["at", 1, 99], key("Backspace"), key("Meta+z"));
text("keys reach back from a selection", LINES, ["sel", 0, 5, 1, 6], key(LEFT));
text("keys reach on from a selection backwards", LINES, ["sel", 1, 6, 0, 5], key("Meta+Shift+ArrowDown"));
text("keys leave a selection from its start", LINES, ["sel", 0, 5, 1, 6], key("Meta+ArrowRight"));
text("keys cross a block's edge by one", LINES, ["at", 1, 0], key("Alt+Shift+ArrowLeft"));
text("keys go up from a selection's start", "one\n\ntwo\n\nthree", ["sel", 1, 1, 2, 2], key(UP));

const Z = key("Meta+z"), REZ = key("Meta+Shift+z"), WAITED = ["wait", 700];
text("undo puts the caret where the old history did", "1. one\\\ntwo\n   - beta\n   - 😀\n\n> a.b\n>\n> the plan 😀", ["sel", 1, 0, 0, 1], ["type", "1"], key("Delete"), ["at", 3, 0], key("Enter"), key("Delete"), Z);
text("typing in one place is one step back", "ab", ["at", 0, 2], ["type", "cd"], Z);
text("a pause starts a new step back", "ab", ["at", 0, 2], ["type", "c"], WAITED, ["type", "d"], Z);
text("typing elsewhere starts a new step back", "one two", ["at", 0, 7], ["type", "x"], ["at", 0, 0], ["type", "y"], Z);
text("redo survives a caret move", "ab", ["at", 0, 2], ["type", "c"], Z, ["at", 0, 0], REZ);
text("a change ends redo", "ab", ["at", 0, 2], ["type", "c"], Z, ["at", 0, 0], ["type", "y"], REZ);
text("undo puts the selection back", "one two", ["sel", 0, 0, 0, 3], key("Backspace"), Z);
text("undo of a shortcut's list after words", "", ["at", 0, 0], ["type", "- ab"], WAITED, ["type", "c"], Z, Z);
text("undo after Tab and words", "- a\n- b", ["at", 1, 1], key("Tab"), ["type", "x"], Z);
text("words typed over a selection keep its marks", "**bold** and", ["sel", 0, 0, 0, 4], ["type", "new"]);
text("Backspace forgets a mark picked for typing", "ab", ["at", 0, 2], key("Meta+b"), key("Backspace"), ["type", "x"]);
text("⇧⌘B where no quote can be is bold", "- ab", ["sel", 0, 0, 0, 2], key("Meta+Shift+b"));
text("a heading made of code keeps its breaks", "```\na\nb\n```", ["at", 0, 1], ["format", "heading"]);
text("a line that looks like a list is escaped on every line", "a\\\n\\- b", ["at", 0, 1], ["type", "x"]);
const NESTED = "- [ ] zero\n- [ ] a\n\n  1. v2\n  2. xx";
text("Tab in a numbered list in a checklist moves the task", NESTED, ["at", 2, 1], key("Tab"));
text("Shift+Tab in a numbered list in a checklist lifts the task", NESTED, ["at", 3, 1], key("Shift+Tab"));
text("Delete at a nested item's end before its parent's sibling", "- [ ] an *it* end\n\n  - [ ] http\n\n- [ ] (see)", ["at", 1, 99], key("Delete"));
text("Delete that cannot join changes nothing of the next item", "- see\n  - [ ] ok\n- beta\n  1. two", ["at", 1, 99], key("Delete"));
text("keys a name by ⏎ goes where the typed @ was", "- one\n- two", ["sel", 0, 0, 1, 3], ["type", "@"], key("Enter"));
const CHECKS = "abc\n\n- [ ] de\n- [ ] fg";
text("keys ⇧→ stops at a checkbox", CHECKS, ["at", 0, 3], key("Shift+ArrowRight"));
text("keys ⇧← stops at a checkbox", CHECKS, ["at", 2, 0], key("Shift+ArrowLeft"));
text("keys ⌥⇧→ passes a checkbox", CHECKS, ["at", 0, 3], key("Alt+Shift+ArrowRight"));
const GRID = "before words\n\n| Aaaa | Bbbb |\n| --- | --- |\n| cccc | dddd |\n\nafter words";
text("keys ↑ from a cell goes to the start of the one above", GRID, ["at", 3, 2], key(UP));
text("keys ↓ from the last row leaves the table", GRID, ["at", 4, 2], key("ArrowDown"));
text("keys ↑ from the first row leaves the table", GRID, ["at", 2, 2], key(UP));
text("keys ⇧↑ on the first line stays past its anchor", "abcdefgh", ["sel", 0, 3, 0, 6], key("Shift+ArrowUp"));
text("keys ⇧↓ on the last line stays past its anchor", "abcdefgh", ["sel", 0, 6, 0, 3], key("Shift+ArrowDown"));
const TAB = key("Tab"), BOXES = "aa\n\n- [ ] one\n- [ ] two";
text("keys Tab from the text goes to the first box, which Space ticks", BOXES, ["at", 0, 1], TAB, key(" "), ["type", "z"]);
text("keys Tab walks the boxes", BOXES, ["at", 0, 1], TAB, TAB, key(" "));
text("keys Shift+Tab from the first box comes back", BOXES, ["at", 0, 1], TAB, key("Shift+Tab"), ["type", "w"]);
text("keys a box takes no letters or arrows", BOXES, ["at", 0, 1], TAB, ["type", "z"], key("ArrowRight"), key("Backspace"));
text("keys ⌘Z from a box undoes", BOXES, ["at", 0, 1], ["type", "q"], TAB, Z);
text("keys Return on a box splits at the caret", BOXES, ["at", 0, 1], TAB, key("Enter"));
text("keys ⌘B on a box is the editor's", BOXES, ["sel", 0, 0, 0, 2], TAB, key("Meta+b"));
text("redo with nothing to redo keeps typing together", "abc", ["at", 0, 1], ["type", "y"], key("Meta+Shift+z"), ["type", "z"], key("Meta+z"));
text("keys ⇧⌥↓ moves across a hard break", "abc\\\ndef", ["at", 0, 1], key("Alt+Shift+ArrowDown"));
text("keys ⌥↑ stops at a hard break", "abc\\\ndef", ["at", 0, 5], key("Alt+ArrowUp"));
text("a space before a number keeps it plain", "", ["at", 0, 0], ["type", " 3. "]);
text("keys inline code keeps a typed star", "", ["at", 0, 0], key("Meta+e"), ["type", "* "]);
text("keys Return after a dash in inline code", "", ["at", 0, 0], key("Meta+e"), ["type", "-"], key("Enter"));
text("uppercase X stays plain", "", ["at", 0, 0], ["type", "[X] "]);
text("a pipe in brackets starts an unchecked task", "", ["at", 0, 0], ["type", "[|] "]);
text("keys ⇧↑ shrinks a selection before replacing it", "1. v2\n2. (see)", ["sel", 1, 99, 2, 2], key("Shift+ArrowUp"), ["type", "."]);
text("keys ⇧⌥↑ stops at the anchor across blocks", "abc\n\ndef", ["sel", 0, 3, 1, 1], key("Alt+Shift+ArrowUp"));
text("keys ⌘⇧← on a box leaves the selection alone", "abc\n\n- [ ] task\n- [ ] b", ["at", 0, 2], ["type", "y"], key("Tab"), key("Meta+Shift+ArrowLeft"));
text("keys ⌘Backspace on a box leaves the words alone", "abc\n\n- [ ] task\n- [ ] b", ["at", 0, 2], ["type", "y"], key("Tab"), key("Meta+Backspace"));
text("typing over a break after bold", "**a**\n\nbc", ["sel", 0, 1, 1, 1], ["type", "xy"]);
text("Bold around a single emoji between letters", "abc", ["at", 0, 1], key("Meta+b"), ["type", "😀"]);

const CODE = "```\nab\n```\n\ncd";
text("Shift+Enter in code leaves it for a new line", CODE, ["at", 0, 1], key("Shift+Enter"), ["type", "q"]);
text("Shift+Enter in code keeps the selected words", CODE, ["sel", 0, 0, 0, 2], key("Shift+Enter"), ["type", "q"]);
const QUOTED = "```\n\n```\n\n> one\\\n> two\n>\n> the plan";
text("Return from empty code into a quote takes only the words", QUOTED, ["sel", 0, 0, 1, 2], key("Enter"), ["type", "z"]);
text("Return from empty code to a quote's end joins what is left", QUOTED, ["sel", 0, 0, 2, 3], key("Enter"), ["type", "z"]);
text("a mark shortcut after a line break stays words", "ab", ["at", 0, 2], key("Shift+Enter"), ["type", "**x** z"]);
text("a list shortcut after a line break at the start stays words", "ok", ["at", 0, 0], key("Meta+Enter"), ["type", "[x] "]);
text("--- in a heading makes a rule before it", "## ab", ["at", 0, 0], ["type", "---z"]);
text("a block made code from struck words is a step of its own", "~~gone~~ kept", ["sel", 0, 0, 0, 2], ["type", "1"], ["format", "code"], Z);
text("typing after code turned into a paragraph is a step of its own", "```\na\nb\n```", ["at", 0, 0], ["format", "code"], ["type", "xy"], Z);

text("keys letters on a box take the selection's place", "abc\n\n- [ ] one\n- [ ] two", ["sel", 0, 1, 1, 2], key("Tab"), ["type", "xy"]);
text("Delete over two items from the first's end takes the words", "- done!\n- beta", ["sel", 1, 2, 0, 99], key("Delete"));
for (const [name, pre, ...keys] of [
	["⌫ on a box deletes a selection", ["sel", 0, 1, 1, 2], "Backspace"],
	["⌫ on a box deletes all selected", ["at", 0, 1], "Meta+a", "Backspace"],
	["⌥⌫ on a box at a block's start joins", ["at", 1, 0], "Alt+Backspace"],
	["⌦ on a box at a block's end joins", ["at", 2, 99], "Delete"],
]) {
	const TWO = "abc\n\ndef\n\n- [ ] one\n- [ ] two";
	const [first, ...rest] = keys;
	const all = first === "Meta+a" ? [key(first), TAB, ...rest.map(key)] : [TAB, ...keys.map(key)];
	text(`keys ${name}`, TWO, pre, ...all);
}

text("Shift+Tab from the first cell lifts its bullet item", "- abc", ["at", 0, 1], ["format", "table"], key("Shift+Tab"), ["type", "y"]);
text("Shift+Tab from the first cell lifts its task item", "- [ ] abc", ["at", 0, 1], ["format", "table"], key("Shift+Tab"), ["type", "y"]);
text("typing over empty code through the end of a quote stays in code", "```\n```\n\n> after\n\nlast", ["sel", 0, 0, 1, 5], ["type", "xyz"]);
text("Delete from a list into a paragraph takes the whole selection", "- one\n- two\n\nend", ["sel", 0, 3, 2, 1], key("Delete"));
text("code over a line break undoes apart from typing at the start", "one\\\ntwo", ["at", 0, 0], ["type", "x"], ["format", "code"], key("Meta+z"));

const CELLS = "| Name | Owner |\n|---|---|\n| Editor | Finn |\n\nomega";
text("typing over a cell's end to the next cell is a caret's typing", CELLS, ["sel", 2, 6, 3, 0], ["type", "y"]);
text("typing from a cell's start into the next takes that cell's words", CELLS, ["sel", 2, 0, 3, 0], ["type", "y"]);
text("typing from the last cell out of the table takes no words", CELLS, ["sel", 3, 4, 4, 0], ["type", "y"]);

const BREAK = "one\\\ntwo";
text("keys a word back over a line break", BREAK, ["sel", 0, 4, 0, 4], key("Alt+ArrowLeft"), ["type", "y"]);
text("keys a word on over a line break", BREAK, ["sel", 0, 3, 0, 3], key("Alt+ArrowRight"), ["type", "y"]);
text("keys a line stretched back over a line break", BREAK, ["sel", 0, 4, 0, 4], key("Meta+Shift+ArrowLeft"), ["type", "y"]);
text("keys a line stretched on over a line break", BREAK, ["sel", 0, 3, 0, 3], key("Meta+Shift+ArrowRight"), ["type", "y"]);
text("keys a word back over a line of code", "```\nab cd\nef gh\n```", ["sel", 0, 6, 0, 6], key("Alt+ArrowLeft"), ["type", "y"]);
text("bold taken off inside bold and undone", "a **bold** b", ["sel", 0, 3, 0, 3], ["type", "zz"], ["format", "bold"], key("Meta+z"));

text("keys letters on a box leave words of one block alone", "(see)\n\n- [x] aa", ["sel", 0, 0, 0, 1], key("Tab"), ["type", "c"]);
text("keys a bar button after Tab hands the keys back", "- [x] ab", ["at", 0, 2], key("Tab"), ["format", "italic"], ["type", "1"]);

text("keys a word on past the last word keeps the selection", "hello world", ["sel", 0, 3, 0, 11], key("Alt+ArrowRight"), ["type", "y"]);

text("keys a word back from the first place keeps the selection", "hello world", ["sel", 0, 8, 0, 0], key("Alt+ArrowLeft"), ["type", "y"]);

text("keys a word back behind a box drops the selection", "- [ ] hello world", ["sel", 0, 8, 0, 0], key("Alt+ArrowLeft"), ["type", "y"]);

text("keys a letter stretched back out of a table takes no words", "beta\n\n| A | B |\n|---|---|\n| c | d |", ["sel", 1, 0, 1, 0], key("Shift+ArrowLeft"), ["type", "y"]);

// Cells picked together (prosemirror-tables), and what every key and button then does.
// A rule picked and dragged to another place.
{
	const take = ["press", "rule", 0, "on"];
	const to = (n, where = "on") => ["drag", ["rule", 0, "on"], ["p", n, where]];
	const TEXT = "ab\n\n---\n\ncd\n\nef";
	for (const [name, md, ...steps] of [
		["after the last", TEXT, take, to(2)],
		["after a middle one", TEXT, take, to(1)],
		["where it was", TEXT, take, to(0)],
		["above the first", TEXT, take, to(0, "above")],
		["under the text", TEXT, take, to(2, "below")],
		["then typed", TEXT, take, to(2), ["type", "x"]],
		["then undone", TEXT, take, to(2), ["key", "Meta+z"]],
		["not picked first", TEXT, to(2)],
		["out of a quote", "> a\n>\n> ---\n>\n> b\n\ncd", take, to(2)],
		["into a list", "ab\n\n---\n\n- x\n- y\n\nz", take, to(2)],
		["above a line", TEXT, take, to(2, "above")],
	])
		beside(`move ${name}`, md, [...steps]);
}

const CELLDOC = "intro\n\n| Name | Owner | Due |\n|---|---|---|\n| Editor | Finn | May |\n| Timeline | Maya | June |\n\nomega";
const drag = (a, b) => ["drag", ["p", a, "on"], ["p", b, "on"]];
const CELLHOLDS = {
	"down and right": [drag(4, 8)],
	"a row": [drag(4, 6)],
	"a column": [drag(2, 8)],
	"up and left": [drag(8, 4)],
	"the whole": [drag(1, 9)],
	"one by three clicks": [["triple", "p", 4, "on"]],
	"by shift-click": [["at", 4, 2], press("p", 8, "on", "Shift")],
	"by shift-click again": [drag(4, 5), press("p", 8, "on", "Shift")],
	"by shift-right": [["at", 4, 99], key("Shift+ArrowRight")],
	"by shift-down": [["at", 4, 1], key("Shift+ArrowDown")],
};
const CELLACTIONS = {
	held: [],
	typed: [["type", "x"]],
	"typed two": [["type", "xy z"]],
	"a list typed": [["type", "- x"]],
	Backspace: [key("Backspace")],
	Delete: [key("Delete")],
	"Alt+Backspace": [key("Alt+Backspace")],
	"Meta+Backspace": [key("Meta+Backspace")],
	"Control+h": [key("Control+h")],
	"Control+d": [key("Control+d")],
	"Control+t": [key("Control+t")],
	Enter: [key("Enter"), ["type", "x"]],
	"Shift+Enter": [key("Shift+Enter"), ["type", "x"]],
	"Meta+Enter": [key("Meta+Enter"), ["type", "x"]],
	Tab: [key("Tab"), ["type", "x"]],
	"Shift+Tab": [key("Shift+Tab"), ["type", "x"]],
	Left: [key("ArrowLeft"), ["type", "x"]],
	Right: [key("ArrowRight"), ["type", "x"]],
	Up: [key("ArrowUp"), ["type", "x"]],
	Down: [key("ArrowDown"), ["type", "x"]],
	"Shift+Left": [key("Shift+ArrowLeft"), ["type", "x"]],
	"Shift+Right": [key("Shift+ArrowRight"), ["type", "x"]],
	"Shift+Up": [key("Shift+ArrowUp"), ["type", "x"]],
	"Shift+Down": [key("Shift+ArrowDown"), ["type", "x"]],
	"Alt+Left": [key("Alt+ArrowLeft"), ["type", "x"]],
	"Meta+Right": [key("Meta+ArrowRight"), ["type", "x"]],
	Escape: [key("Escape"), ["type", "x"]],
	"Meta+Left": [key("Meta+ArrowLeft"), ["type", "x"]],
	"Alt+Right": [key("Alt+ArrowRight"), ["type", "x"]],
	"Meta+Up": [key("Meta+ArrowUp"), ["type", "x"]],
	"Meta+Down": [key("Meta+ArrowDown"), ["type", "x"]],
	"Control+a": [key("Control+a"), ["type", "x"]],
	"Control+e": [key("Control+e"), ["type", "x"]],
	"Control+f": [key("Control+f"), ["type", "x"]],
	"Control+b": [key("Control+b"), ["type", "x"]],
	"Control+n": [key("Control+n"), ["type", "x"]],
	"Control+p": [key("Control+p"), ["type", "x"]],
	"Meta+Shift+Left": [key("Meta+Shift+ArrowLeft"), ["type", "x"]],
	"Meta+Shift+Right": [key("Meta+Shift+ArrowRight"), ["type", "x"]],
	all: [key("Meta+a"), ["type", "x"]],
	undone: [key("Backspace"), key("Meta+z")],
	"typed undone": [["type", "x"], key("Meta+z")],
	"undone then typed": [key("Backspace"), key("Meta+z"), ["type", "x"]],
	"undone redone": [key("Backspace"), key("Meta+z"), key("Meta+Shift+z")],
	"Meta+b": [key("Meta+b")],
	"Meta+b twice": [key("Meta+b"), key("Meta+b")],
	"Meta+b then typed": [key("Meta+b"), ["type", "x"]],
	heading: [["format", "heading"]],
	list: [["format", "list"]],
	checklist: [["format", "checklist"]],
	table: [["format", "table"]],
	quote: [["format", "quote"]],
	code: [["format", "code"]],
	bold: [["format", "bold"]],
	italic: [["format", "italic"]],
	mention: [["format", "mention"]],
	link: [["link", "https://a.com"]],
	slash: [["type", "/he"], ["pick", "heading"]],
	at: [["type", "@bu"], ["pick", "@Builder"]],
	copy: [["clip", "copy"]],
	cut: [["clip", "cut"]],
	"cut undone": [["clip", "cut"], key("Meta+z")],
	paste: [["paste", "p\n\nq"]],
	"paste a line": [["paste", "p"]],
	"paste cells": [["paste", "", "<table><tbody><tr><td><p>p</p></td><td><p><strong>q</strong></p></td></tr></tbody></table>"]],
	"paste a column": [["paste", "", "<table><tbody><tr><td><p>p</p></td></tr><tr><td><p>q</p></td></tr></tbody></table>"]],
};
const cells = (name, md, ...steps) => cases.push({ name: `cells: ${name}`, in: md, steps });
const CELLEVERY = ["down and right", "by shift-right"];
const CELLCOMMON = ["held", "typed", "Backspace", "Enter", "Tab", "Right", "copy", "paste a line", "paste cells", "bold", "undone"];
for (const [hold, pre] of Object.entries(CELLHOLDS)) {
	for (const [action, steps] of Object.entries(CELLACTIONS)) {
		if (CELLEVERY.includes(hold) || CELLCOMMON.includes(action)) cells(`${hold} ${action}`, CELLDOC, ...pre, ...steps);
	}
}
for (const [name, ...steps] of [
	["drag out of the table", drag(4, 10), ["type", "x"]],
	["drag out of the table backwards", drag(8, 0), ["type", "x"]],
	["drag into the table", drag(0, 4), ["type", "x"]],
	["drag up into the table", drag(10, 8), ["type", "x"]],
	["shift-click outside", drag(4, 5), press("p", 10, "on", "Shift"), ["type", "x"]],
	["shift-click into cells from before", ["at", 0, 2], press("p", 8, "on", "Shift"), ["type", "x"]],
	["shift-click its own cell", ["at", 4, 1], press("p", 4, "on", "Shift"), ["type", "x"]],
	["click after", drag(4, 8), press("p", 5, "on"), ["type", "x"]],
	["shift-right twice", ["at", 4, 99], key("Shift+ArrowRight"), key("Shift+ArrowRight"), key("Backspace")],
	["shift-right then down", ["at", 4, 99], key("Shift+ArrowRight"), key("Shift+ArrowDown"), key("Backspace")],
	["shift-right past the row", ["at", 6, 99], key("Shift+ArrowRight"), ["type", "x"]],
	["shift-right back", ["at", 4, 99], key("Shift+ArrowRight"), key("Shift+ArrowLeft"), key("Backspace")],
	["shift-left at a start", ["at", 5, 0], key("Shift+ArrowLeft"), key("Backspace")],
	["shift-left within", ["at", 5, 1], key("Shift+ArrowLeft"), key("Backspace")],
	["shift-up", ["at", 7, 1], key("Shift+ArrowUp"), key("Backspace")],
	["shift-up from the head row", ["at", 2, 1], key("Shift+ArrowUp"), ["type", "x"]],
	["shift-down from the last row", ["at", 8, 1], key("Shift+ArrowDown"), ["type", "x"]],
	["a selection in a cell stretched out", ["sel", 4, 1, 4, 3], key("Shift+ArrowDown"), ["type", "x"]],
	["triple click outside a table", ["triple", "p", 0, "on"], ["type", "x"]],
	["all deleted", ["at", 4, 1], key("Meta+a"), key("Backspace")],
]) {
	cells(name, CELLDOC, ...steps);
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

/**
 * Types as a keyboard does. Playwright only inserts a letter its layout has no key for, which the
 * browser handles differently over a selection and without focus: `é` gets a key press of its own.
 * An emoji comes from the Mac's picker, which does insert.
 */
async function type(page, text) {
	page.cdp ??= await page.context().newCDPSession(page);
	for (const c of text) {
		// No picker puts an emoji into a box: there it is a key like any other.
		const onBox = c.length > 1 && (await page.evaluate(() => document.activeElement.tagName === "INPUT"));
		if (/[ -~]/.test(c) || (c.length > 1 && !onBox)) await page.keyboard.type(c);
		else {
			await page.cdp.send("Input.dispatchKeyEvent", { type: "keyDown", key: c, text: c });
			await page.cdp.send("Input.dispatchKeyEvent", { type: "keyUp", key: c });
		}
		// A space ticks a box, which gives the text back its keys only at the next frame: no hand is
		// that fast.
		if (c === " ") await frames(page);
	}
}

async function run(page, [verb, ...args], one) {
	const bar = page.locator(".fmt--floating");
	const named = (name) =>
		bar.getByRole("button", { name: name[0].toUpperCase() + name.slice(1), exact: true });
	if (verb === "at" || verb === "sel") {
		const from = await place(page, args[0], args[1]);
		if (from === undefined) return false;
		await select(page, from, verb === "at" ? from : await place(page, args[2], args[3]));
	} else if (verb === "type") await type(page, args[0]);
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
	} else if (verb === "triple") {
		const at = await spot(page, args);
		if (!at) return false;
		await page.waitForTimeout(Math.max(0, pressed + 550 - Date.now()));
		await page.mouse.click(at[0], at[1], { clickCount: 3, delay: 20 });
		pressed = Date.now();
	} else if (verb === "drag") {
		const from = await spot(page, args[0]);
		const to = await spot(page, args[1]);
		if (!from || !to) return false;
		await page.waitForTimeout(Math.max(0, pressed + 550 - Date.now()));
		await page.mouse.move(...from);
		// A hand's drag: the page sees each move before the next, and the editor its selection.
		await page.mouse.down();
		await frames(page);
		for (let i = 1; i <= 5; i++) {
			const part = (a, b) => a + ((b - a) * i) / 5;
			await page.mouse.move(part(from[0], to[0] + 30), part(from[1], to[1]));
			await frames(page);
		}
		await page.mouse.up();
		pressed = Date.now();
	} else if (verb === "clip" || verb === "paste") {
		// Never the Mac's clipboard: an event of its own with its own data.
		const copied = await page.evaluate(
			([type, text, html]) => {
				const data = new DataTransfer();
				if (text !== null) data.setData("text/plain", text);
				if (html) data.setData("text/html", html);
				const view = document.querySelector(".doc-text .tiptap");
				view.dispatchEvent(new ClipboardEvent(type, { clipboardData: data, bubbles: true, cancelable: true }));
				return [data.getData("text/plain"), data.getData("text/html")];
			},
			verb === "paste" ? ["paste", args[0], args[1]] : [args[0], null],
		);
		if (verb === "clip") one.copied = copied;
	} else throw new Error(verb);
	await frames(page);
}

/** The saved text and how many steps undo and redo hold. */
const history = (page) =>
	page.evaluate(() => {
		const { storage, state } = document.querySelector(".doc-text .tiptap").editor;
		const { done, undone } = state.plugins.find((p) => p.key.startsWith("history$")).getState(state);
		return [storage.markdown.getMarkdown(), done.eventCount, undone.eventCount];
	});

const own = process.env.CASES;
// ONLY=<prefix> records only the cases named so, and keeps the rest of the file.
const only = process.env.ONLY ?? "";
const list = own ? JSON.parse(fs.readFileSync(own, "utf-8")) : cases.filter((c) => c.name.startsWith(only));
const dropped = new Set();
await withOldEditor(old, async (page) => {
	for (const [n, one] of list.entries()) {
		if (n % 200 === 0) console.log(`${n} of ${list.length}`);
		// What the old editor hangs on is found by the last name.
		if (own) console.log(`> ${one.name}`);
		await page.mouse.move(0, 0);
		// The kill ring is the whole page's: a case that asks for it starts from a known word.
		if (own) {
			await open(page, "zz");
			await frames(page);
			await run(page, ["at", 0, 2], one);
			await run(page, ["key", "Alt+Backspace"], one);
		}
		// Control+K above opens the app's Find, over the page's buttons.
		if (one.name.startsWith("text: ")) await page.keyboard.press("Escape");
		await open(page, one.in);
		await frames(page);
		// Focusing by command alone can swallow the first arrow to the start in the old editor.
		if (own && ["at", "sel"].includes(one.steps[0]?.[0])) {
			const pos = await place(page, ...one.steps[0].slice(1));
			if (pos !== undefined) {
				const { left, top, bottom } = await page.evaluate(
					(pos) => document.querySelector(".doc-text .tiptap").editor.view.coordsAtPos(pos), pos,
				);
				await page.mouse.click(left, (top + bottom) / 2);
			}
		}
		for (const step of one.steps) {
			if ((await run(page, step, one)) === false) dropped.add(one);
			if (own && step[0] === "key" && step[1].endsWith("+z")) (one.history ??= []).push(await history(page));
			// A case from a file ends where the focus leaves the text: what follows is the page's.
			if (own && step[0] === "key" && !(await page.evaluate(() => !!document.activeElement.closest(".doc-text .tiptap")))) break;
		}
		await page.waitForTimeout(20);
		if (dropped.has(one)) continue;
		if (own) one.depth = (await history(page)).slice(1);
		if (own || /^(beside: |text: |cells: |bar: table in (cells|outofquote)$)/.test(one.name)) one.sel = await selected(page);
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
const anew = (c) => (only ? c.name.startsWith(only) : /^(bar|menu|beside|text|cells): /.test(c.name));
const kept = own ? [] : JSON.parse(fs.readFileSync(file, "utf-8")).filter((c) => !anew(c));
// The old editor can split an emoji in two, which the native tests cannot read.
const whole = (_, v) => (typeof v === "string" ? v.toWellFormed() : v);
fs.writeFileSync(own ? `${own}.out` : file, `${JSON.stringify([...kept, ...made], own ? whole : null, 1)}\n`);
console.log(`${made.length} cases, ${dropped.size} without the piece to press`);
