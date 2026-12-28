// Records in the real old message box what real key presses do to its text, its caret and what it
// sends, into applications/native/src/box_keys.json:
//   node tools/parity/record-box.mjs <old checkout>
// Needs what record-editor.mjs needs. The box is wide enough that the text below never wraps.
import * as fs from "node:fs";
import * as path from "node:path";
import { withOldEditor } from "./old-editor.mjs";

const file = path.resolve(import.meta.dirname, "../../applications/native/src/box_keys.json");
const TEXT = "one two, three.four  five\nsecond don't 42.5 line\n\nlast (x) e_f-g";
// Carets: the start, inside a word, at a space, at punctuation, a line's end and start, the empty
// line, the end; then a selection made forwards and one made backwards.
const STARTS = [[0, 0], [5, 5], [7, 7], [14, 14], [25, 25], [26, 26], [50, 50], [63, 63], [4, 12], [30, 17]];
const MOVES = [
	"ArrowLeft", "ArrowRight", "Alt+ArrowLeft", "Alt+ArrowRight", "Meta+ArrowLeft", "Meta+ArrowRight",
	"ArrowUp", "ArrowDown", "Alt+ArrowUp", "Alt+ArrowDown", "Meta+ArrowUp", "Meta+ArrowDown",
	"Home", "End", "Control+a", "Control+e", "Control+f", "Control+b", "Control+n", "Control+p",
];
// Control+K opens Find, so it belongs to the sidebar.
const DELETES = [
	"Backspace", "Delete", "Alt+Backspace", "Alt+Delete", "Meta+Backspace", "Meta+Delete", "Control+o",
	"Control+h", "Control+d", "Control+t",
];
const keys = [...MOVES, ...MOVES.map((k) => `Shift+${k}`), ...DELETES, "Meta+a"];

const FLOWS = {
	"first two letters undone": ["type:ab", "Meta+z"],
	"first two letters redone": ["type:ab", "Meta+z", "Meta+Shift+z"],
	"restore the start of the line": ["type:one two", "Meta+Backspace", "Control+y"],
	"transpose accented letters": ["paste:éà", "Control+t"],
	"transpose Japanese letters": ["paste:あい", "Control+t"],
	"transpose beside emoji": ["paste:a😀b", "Control+t"],
	"transpose beside a combining mark": ["paste:áb", "Control+t"],
	"paste with lone carriage return": ["paste:a\rb"],
	"undo Windows paste": ["paste:a\r\nb", "Meta+z"],
	"redo Windows paste": ["paste:a\r\nb", "Meta+z", "Meta+Shift+z"],
	"typed, then undone": ["type:hello world", "Meta+z"],
	"typed, undone, redone": ["type:hello world", "Meta+z", "Meta+Shift+z"],
	"two words, undone twice": ["type:one two", "Meta+z", "Meta+z"],
	"a line break between, undone": ["type:one", "Shift+Enter", "type:two", "Meta+z"],
	"a line break between, undone twice": ["type:one", "Shift+Enter", "type:two", "Meta+z", "Meta+z"],
	"a delete, undone": ["type:one two", "Alt+Backspace", "Meta+z"],
	"deletes one by one, undone": ["type:abcdef", "Backspace", "Backspace", "Meta+z"],
	"typed after a move, undone": ["type:one", "ArrowLeft", "type:x", "Meta+z"],
	"pasted, undone": ["type:a ", "paste:big words\nand more", "Meta+z"],
	"pasted over a selection, undone": ["type:abc", "Meta+a", "paste:xy", "Meta+z"],
	"a name picked, undone": ["type:hi @bu", "Enter", "Meta+z"],
	"a name picked by Tab, typed on, undone": ["type:@bu", "Tab", "type:look", "Meta+z"],
	"a word made bold, undone": ["type:hi there", "Alt+Shift+ArrowLeft", "click:Bold", "Meta+z"],
	"a word made bold, undone, redone": ["type:hi there", "Alt+Shift+ArrowLeft", "click:Bold", "Meta+z", "Meta+Shift+z"],
	"a list made, typed, undone": ["type:hi", "click:List", "type:x", "Meta+z"],
	"a list made, typed, undone three times": ["type:hi", "click:List", "type:x", "Meta+z", "Meta+z", "Meta+z"],
	"typed around a pick, undone twice": ["type:hi @bu", "Enter", "type:ab", "Meta+z", "Meta+z", "Meta+z"],
	"all made bold, then typed": ["type:hi", "Meta+a", "click:Bold", "type:z"],
	"a word made bold, then typed": ["type:hi there", "Alt+Shift+ArrowLeft", "click:Bold", "type:z"],
	"a word made bold, typed, undone twice": ["type:hi", "Meta+a", "click:Bold", "type:z", "Meta+z", "Meta+z"],
	"a move between two deletes, undone": ["type:abcd", "Backspace", "ArrowLeft", "Backspace", "Meta+z"],
	"a forward delete, undone": ["type:abcd", "ArrowLeft", "ArrowLeft", "Delete", "Meta+z"],
	"a delete with a selection, undone": ["type:abcd", "Shift+ArrowLeft", "Shift+ArrowLeft", "Backspace", "Meta+z"],
	"a word deleted, undone, redone": ["type:one two", "Alt+Backspace", "Meta+z", "Meta+Shift+z"],
	"a line break, undone": ["type:ab", "Shift+Enter", "Meta+z"],
	"sent, then undone": ["type:hello", "Enter", "Meta+z"],
	"sent, then redone": ["type:hello", "Enter", "Meta+Shift+z"],
	"cleared, then undone": ["type:hello", "Meta+a", "Backspace", "Meta+z"],
	"sent by Return": ["type:  spaced out  ", "Enter"],
	"sent by Command and Return": ["type:hello", "Meta+Enter"],
	"sent by Control and Return": ["type:hello", "Control+Enter"],
	"sent by Option and Return": ["type:hello", "Alt+Enter"],
	"Shift and Return starts a line": ["type:hello", "Shift+Enter", "type:there"],
	"Command, Shift and Return": ["type:hello", "Meta+Shift+Enter", "type:x"],
	"only blanks are not sent": ["type:   ", "Enter"],
	"Return in an empty box": ["Enter"],
	"Return with the picker open": ["type:@bu", "Enter"],
	"Shift and Return with the picker open": ["type:@bu", "Shift+Enter"],
	"Command and Return with the picker open": ["type:@bu", "Meta+Enter"],
	"Tab with the picker open": ["type:@bu", "Tab"],
	"Shift and Tab with the picker open": ["type:@bu", "Shift+Tab"],
	"Escape with the picker open": ["type:@bu", "Escape"],
	"Escape, then Return": ["type:@bu", "Escape", "Enter"],
	"Escape with the picker closed": ["type:hello", "Escape"],
	"Tab with the picker closed": ["type:hello", "Tab", "type:x"],
	"Shift and Tab with the picker closed": ["type:hello", "Shift+Tab", "type:x"],
	"Up in an empty box": ["ArrowUp", "type:x"],
	"Down with the picker open": ["type:@", "ArrowDown", "Enter"],
	"Up with the picker open": ["type:@", "ArrowUp", "Enter"],
	"Command and Up with the picker open": ["type:@", "Meta+ArrowUp", "Enter"],
	"Shift and Down with the picker open": ["type:@", "Shift+ArrowDown", "Enter"],
	"a long text pasted": [`paste:${"word ".repeat(2000)}`, "Enter"],
	"several lines pasted": ["paste:one\ntwo\n\nthree", "Enter"],
	"a paste with Windows line ends": ["paste:one\r\ntwo\rthree", "Enter"],
	"a paste with tabs": ["paste:a\tb", "Enter"],
	"typed over a selection": ["type:hello", "Shift+ArrowLeft", "Shift+ArrowLeft", "type:p"],
};

await withOldEditor(path.resolve(process.argv[2]), async (page) => {
	const sent = [];
	await page.context().route("**/api/actions/send_message", (route) => {
		sent.push(route.request().postDataJSON().text);
		return route.fulfill({ json: { ok: true, data: {} } });
	});
	const address = new URL("/conversations/demo-thread-pricing-q4", page.url()).href;
	const box = page.getByRole("textbox", { name: "Reply" });
	const state = () =>
		box.evaluate((el) => [el.value, el.selectionStart, el.selectionEnd, el.selectionDirection]);
	const fresh = async () => {
		await page.goto(address, { waitUntil: "networkidle" });
		await box.click();
	};
	await fresh();
	const presses = [];
	for (const [anchor, focus] of STARTS) {
		for (const key of keys) {
			await box.fill(TEXT);
			await box.evaluate(
				(el, [a, f]) => el.setSelectionRange(Math.min(a, f), Math.max(a, f), f < a ? "backward" : "forward"),
				[anchor, focus],
			);
			await page.keyboard.press(key);
			const [text, start, end, direction] = await state();
			const to = direction === "backward" ? [end, start] : [start, end];
			presses.push([anchor, focus, key, to[0], to[1], text === TEXT ? null : text]);
		}
	}
	const flows = [];
	for (const [name, steps] of Object.entries(FLOWS)) {
		await fresh();
		sent.length = 0;
		for (const step of steps) {
			const [kind, ...rest] = step.split(":");
			const value = rest.join(":");
			if (kind === "type") await page.keyboard.type(value);
			else if (kind === "paste") await page.keyboard.insertText(value);
			else if (kind === "click") await page.getByRole("button", { name: value, exact: true }).click();
			else await page.keyboard.press(step);
			await page.waitForTimeout(60);
		}
		const [text, start, end] = await state();
		const picker = (await page.getByRole("listbox").count()) > 0;
		const focused = await box.evaluate((el) => document.activeElement === el);
		flows.push({ name, steps, text, sel: [start, end], sent: [...sent], picker, focused });
	}
	const line = (row) => `\t\t${JSON.stringify(row)}`;
	fs.writeFileSync(
		file,
		`{\n\t"text": ${JSON.stringify(TEXT)},\n\t"presses": [\n${presses.map(line).join(",\n")}\n\t],\n\t"flows": [\n${flows.map(line).join(",\n")}\n\t]\n}\n`,
	);
	console.log(`${presses.length} presses, ${flows.length} flows`);
});
