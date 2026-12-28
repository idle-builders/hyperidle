// Records in the real old editor what pasting does to a document, and what copying out of it puts
// on the clipboard, into crates/editor/tests/data/paste.json:
//   node tools/parity/record-paste.mjs <old checkout> [cases.json [out.json]]
// Without a cases file the list in paste-cases.mjs is recorded.
import * as fs from "node:fs";
import * as path from "node:path";
import { open, withOldEditor } from "./old-editor.mjs";
import { cases } from "./paste-cases.mjs";

const old = path.resolve(process.argv[2]);
const input = process.argv[3];
const file =
	process.argv[4] ?? path.resolve(import.meta.dirname, "../../crates/editor/tests/data/paste.json");
const list = input ? JSON.parse(fs.readFileSync(input, "utf-8")) : [...cases];

/** Runs one case in the page. `at` and `to` are `[n, chars]`: a character of the `n`th textblock. */
function play(one) {
	const editor = document.querySelector(".doc-text .tiptap").editor;
	const { view } = editor;
	const spots = [];
	editor.state.doc.descendants((node, pos) => {
		if (node.isTextblock) spots.push({ pos: pos + 1, size: node.content.size });
		return !node.isTextblock;
	});
	const place = ([n, chars]) => spots[n].pos + Math.min(chars, spots[n].size);
	const where = (at) => {
		let n = -1;
		let found = [-1, 0];
		editor.state.doc.descendants((node, pos) => {
			if (!node.isTextblock) return true;
			n++;
			if (at >= pos + 1 && at <= pos + 1 + node.content.size) found = [n, at - pos - 1];
			return false;
		});
		return found;
	};
	view.focus();
	if (one.all) editor.commands.selectAll();
	else if (one.at) {
		const from = place(one.at);
		editor.commands.setTextSelection({ from, to: one.to ? place(one.to) : from });
	}
	const markdown = () => editor.storage.markdown.getMarkdown();
	const out = {};
	const send = (type, data) => {
		view.dom.dispatchEvent(new ClipboardEvent(type, { clipboardData: data, bubbles: true, cancelable: true }));
	};
	if (one.copy) {
		const data = new DataTransfer();
		send(one.copy === "cut" ? "cut" : "copy", data);
		out.text = data.getData("text/plain");
		out.html = data.getData("text/html");
		if (one.copy === "cut") out.out = markdown();
		return out;
	}
	const data = new DataTransfer();
	if (one.html !== undefined) data.setData("text/html", one.html);
	if (one.text !== undefined) data.setData("text/plain", one.text);
	if (one.vscode) data.setData("vscode-editor-data", one.vscode);
	view.input.shiftKey = !!one.plain;
	view.input.lastKeyCode = null;
	send("paste", data);
	view.input.shiftKey = false;
	out.out = markdown();
	const sel = editor.state.selection;
	out.sel = [...where(sel.from), ...where(sel.to)];
	editor.commands.undo();
	out.undone = markdown() === one.before;
	return out;
}

await withOldEditor(old, async (page) => {
	const results = [];
	let done = 0;
	for (const one of list) {
		await open(page, one.in);
		const before = await page.evaluate(
			() => document.querySelector(".doc-text .tiptap").editor.storage.markdown.getMarkdown(),
		);
		try {
			const result = await page.evaluate(play, { ...one, before });
			results.push({ ...one, ...result });
			if (!input && one.copy === "copy" && result.html) {
				list.push({ name: `paste back ${one.name}`, in: "word", at: [0, 2], ...result });
			}
		} catch (error) {
			results.push({ ...one, error: String(error).split("\n")[0] });
		}
		if (++done % 200 === 0) console.log(done);
	}
	fs.writeFileSync(file, "[\n" + results.map((row) => JSON.stringify(row)).join(",\n") + "\n]\n");
});
console.log(`${list.length} cases`);
