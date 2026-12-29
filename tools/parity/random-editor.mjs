// Random editing sessions, the same seed giving the same ones, in the old editor and in the native
// window, with what differs sorted and counted:
//   node tools/parity/random-editor.mjs <old checkout> <out dir> <seed> <count>
//   node tools/parity/random-editor.mjs <old checkout> <out dir> <cases.json>   runs those cases
//   … --shrink          cuts each case with other words down to its shortest steps, into short.json
// A recording already in <out dir> is not made again. Needs what old-editor.mjs needs.
import { startWatched } from "./programs.mjs";
import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import * as path from "node:path";

const shrink = process.argv.includes("--shrink");
const [old, dir, what, count] = process.argv.slice(2).filter((a) => a !== "--shrink");
const root = path.resolve(import.meta.dirname, "../..");
const PARTS = 5;

/** The cases of `seed`. */
function generate(seed, count) {
	let a = seed >>> 0;
	const random = () => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = Math.imul(a ^ (a >>> 15), a | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
	};
	const below = (n) => Math.floor(random() * n);
	const pick = (list) => list[below(list.length)];
	const word = () => pick(["alpha", "beta", "go", "the plan", "é", "café", "naïve", "😀", "ok 👍", "x", "hello world", "a.b", "(see)", "done!", "http://x.com", "v2"]);
	const inline = () => {
		const r = random();
		if (r < 0.55) return word();
		if (r < 0.65) return `${word()} ${word()}`;
		const made = ["a **bold** b", "an *it* end", "see [link](https://x.com) now", "a `code` b", "~~gone~~ kept", "one\\\ntwo", "[link](https://x.com)", "**bold**"];
		return r < 0.9 ? pick(made) : `${word()} ${word()} ${word()}`;
	};
	const quote = (s) => s.split("\n").map((l) => (l ? `> ${l}` : ">")).join("\n");
	const lead = (mark, i) => (mark === "-" ? "- " : mark === "1" ? `${i + 1}. ` : pick(["- [ ] ", "- [x] "]));
	const items = (mark) =>
		Array.from({ length: 1 + below(3) }, (_, i) => {
			let s = lead(mark, i) + (random() > 0.06 ? inline() : "");
			if (random() < 0.2) {
				const sub = pick(["-", "1", "t"]);
				const under = Array.from({ length: 1 + below(2) }, (_, j) => lead(sub, j) + word());
				s += `\n${under.map((l) => " ".repeat(mark === "1" ? 3 : 2) + l).join("\n")}`;
			}
			return s;
		}).join("\n");
	const block = () => {
		const r = random();
		if (r < 0.3) return inline();
		if (r < 0.4) return `${"#".repeat(1 + below(3))} ${word()}`;
		if (r < 0.68) return items(r < 0.52 ? "-" : r < 0.6 ? "1" : "t");
		if (r < 0.76) return quote(random() < 0.6 ? inline() : `${inline()}\n\n${inline()}`);
		if (r < 0.8) return quote(items(pick(["-", "1", "t"])));
		if (r < 0.86) return `\`\`\`\n${pick(["ab", "let x = 1;", "a\nb", "  ind\nx", ""])}\n\`\`\``;
		if (r < 0.89) return `- ${word()}\n\n  ${pick([quote(word()), "```\nc\n```", word()])}\n\n- ${word()}`;
		return r < 0.91 ? pick(["-", "1.", "- [ ]", "##", ">", "```\n```"]) : inline();
	};
	const key = (k) => ["key", k];
	return Array.from({ length: count }, (_, n) => {
		const doc = Array.from({ length: pick([1, 1, 2, 2, 3, 3, 4]) }, block).join("\n\n");
		let code = false;
		let lines = 0;
		for (const line of doc.split("\n")) {
			const t = line.replace(/^[> ]*/, "").trim();
			if (t.startsWith("```")) {
				code = !code;
				if (code) lines++;
			} else if (!code && t) lines++;
		}
		const place = () => [below(Math.max(lines, 1)), pick([0, 0, 1, 2, 3, 5, 99, 99])];
		const action = () => {
			const r = random();
			if (r < 0.17) return [["type", pick(["x", "y z", "1", " ", "ab cd", "é", "😀", "more words here", ".", "@", "/", "  "])]];
			if (r < 0.27) return [key(pick(["Enter", "Enter", "Enter", "Shift+Enter"]))];
			if (r < 0.38) return [key(pick(["Backspace", "Delete", "Backspace", "Backspace"]))];
			if (r < 0.43) return [key(pick(["Alt+Backspace", "Meta+Backspace", "Alt+Delete"]))];
			if (r < 0.49) return [key(pick(["Tab", "Tab", "Shift+Tab"]))];
			if (r < 0.62) return [key(pick(["", "", "Shift+", "Alt+", "Meta+", "Alt+Shift+", "Meta+Shift+"]) + pick(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"]))];
			if (r < 0.67) return [["sel", ...place(), ...place()]];
			if (r < 0.7) return [["at", ...place()]];
			if (r < 0.77) return [["format", pick(["heading", "list", "checklist", "table", "quote", "code", "bold", "italic"])]];
			if (r < 0.83) return [key(pick(["b", "i", "e", "Shift+s", "Shift+b", "Shift+7", "Shift+8", "Shift+9", "Alt+0", "Alt+1", "Alt+2", "Alt+3", "Alt+c", "Enter"].map((k) => `Meta+${k}`)))];
			if (r < 0.92) {
				const short = pick(["# ", "## ", "- ", "1. ", "[] ", "[x] ", "> ", "```", "**x** ", "*y* ", "`z` ", "~~w~~ ", "---", "* ", "+ ", "3. "]);
				const pre = random() < 0.6 ? [key("Enter")] : [];
				if (short === "```") return [...pre, ["type", short], key("Enter"), ["type", "c"]];
				return [...pre, ["type", short + pick(["", "a"])]];
			}
			return r < 0.97 ? [key(pick(["Meta+z", "Meta+z", "Meta+Shift+z"]))] : [key("Meta+a")];
		};
		const steps = [random() < 0.75 ? ["at", ...place()] : ["sel", ...place(), ...place()]];
		for (let i = 2 + below(7); i > 0; i--) steps.push(...action());
		return { name: `random ${seed}.${n}`, in: doc, steps };
	});
}

const native = (() => {
	const built = spawnSync("cargo", ["test", "--locked", "-p", "hyperidle-native", "--no-run", "--message-format=json"], {
		cwd: root,
		encoding: "utf-8",
		maxBuffer: 1 << 28,
		stdio: ["ignore", "pipe", "inherit"],
		timeout: 900000,
	});
	if (built.status !== 0) throw new Error("The native tests do not build");
	const tests = built.stdout.split("\n").filter((l) => l.includes('"executable":"')).map((l) => JSON.parse(l));
	return tests.find((t) => t.profile.test && t.target.name === "hyperidle-native").executable;
})();

/** Runs to the end, or until the log stands still for two minutes: the old editor can hang. */
function job(command, args, extra, log) {
	return new Promise((done, fail) => {
		const out = fs.openSync(log, "w");
		const child = startWatched(command, args, { cwd: root, env: { ...process.env, ...extra }, stdio: ["ignore", out, out] });
		let size = -1;
		const watch = setInterval(() => {
			if (size === (size = fs.statSync(log).size)) process.kill(-child.pid, "SIGKILL");
		}, 120000);
		child.on("error", fail);
		child.on("close", (status) => {
			clearInterval(watch);
			fs.closeSync(out);
			if (status === 0) done();
			else fail(new Error(`Run failed, see ${log}`));
		});
	});
}

/** Reuse a recording only for exactly the same inputs, including during shrinking. */
async function record(file, cases) {
	const input = JSON.stringify(cases);
	if (fs.existsSync(`${file}.out`) && fs.existsSync(file) && fs.readFileSync(file, "utf-8") === input) return;
	fs.rmSync(`${file}.out`, { force: true });
	fs.writeFileSync(file, input);
	await job(process.execPath, [path.join(import.meta.dirname, "record-editor.mjs"), path.resolve(old)], { CASES: file }, `${file}.log`);
}

/** The recordings, one after the other: there is one browser. */
let recording = Promise.resolve();

/** Each case as the old editor ends it, and as the native window does. */
async function both(cases, name) {
	const part = Math.ceil(cases.length / Math.min(PARTS, Math.ceil(cases.length / 20)));
	const done = [];
	for (let i = 0; i * part < cases.length; i++) {
		const file = path.join(path.resolve(dir), `${name}.${i}.json`);
		done.push(
			(async () => {
				const mine = cases.slice(i * part, (i + 1) * part);
				recording = recording.catch(() => {}).then(() => record(file, mine));
				await recording;
				fs.rmSync(`${file}.out.here`, { force: true });
				await job(native, ["presses_beside"], { STEP_CASES: `${file}.out`, STEP_REPORT: "1" }, `${file}.res`);
				if (!fs.existsSync(`${file}.out.here`)) throw new Error(`Not run, see ${file}.res`);
				const here = new Map(JSON.parse(fs.readFileSync(`${file}.out.here`)).map((c) => [c.name, c]));
				return JSON.parse(fs.readFileSync(`${file}.out`)).map((c) => [c, here.get(c.name)]);
			})(),
		);
	}
	// Let every recorder close its browser and server even when another part fails.
	const results = await Promise.allSettled(done);
	return results.flatMap((part) => {
		if (part.status === "rejected") throw part.reason;
		return part.value;
	});
}

/** The letters and digits of what was saved, in order: no Markdown signs, blanks or escapes. */
const words = (md) =>
	md
		.replaceAll("&lt;", "<")
		.replaceAll("&gt;", ">")
		.replaceAll("&amp;", "&")
		.split("\n")
		.filter((l) => !/^[>\s]*```/.test(l))
		.map((l) => l.replace(/^[>\s]*(?:(?:\d+[.)]|[-*+])(?:\s+|$))*(?:\[[ xX]\](?:\s+|$))?/, ""))
		.join("\n")
		.replace(/\]\([^)]*\)/g, "")
		.match(/[\p{L}\p{N}\p{M}\p{Extended_Pictographic}]/gu)
		?.join("") ?? "";

/** What differs, the worst first; `null` for nothing. */
function sort([was, is]) {
	if (!is) throw new Error(`Native editor skipped ${was.name}`);
	if (is.parted) return "PARTED";
	// The first name offered after `@` is the demo company's there and the test page's here.
	const named = (md) => md.replace(/@(Maya Chen|Facilitation)/g, "@Builder");
	const texts = [[named(was.out), is.out]];
	for (const [i, h] of (was.history ?? []).entries()) texts.push([named(h[0]), is.history[i]?.[0] ?? ""]);
	if (texts.some(([a, b]) => words(a) !== words(b))) return "WORDS";
	if (texts.some(([a, b]) => a !== b)) return "MARKS";
	const depths = [was.depth, ...(was.history ?? []).map((h) => h.slice(1))];
	const mine = [is.depth, ...is.history.map((h) => h.slice(1))];
	if (JSON.stringify(depths) !== JSON.stringify(mine)) return "DEPTH";
	// A place outside the text is nowhere a caret can be, and picked cells are the table's own.
	const skip = !was.sel || was.sel[1]?.[0] === -1 || ["cells", "all"].includes(was.sel[0]);
	return !skip && JSON.stringify(was.sel) !== JSON.stringify(is.sel) ? "SELECTION" : null;
}

const smaller = ({ name, in: doc, steps }) => {
	const out = [];
	// The first step puts the caret in the text, without which the keys go nowhere.
	for (let i = steps.length - 1; i > 0; i--) out.push({ in: doc, steps: steps.toSpliced(i, 1) });
	const blocks = doc.split("\n\n");
	if (blocks.length > 1) for (let i = 0; i < blocks.length; i++) out.push({ in: blocks.toSpliced(i, 1).join("\n\n"), steps });
	return out.filter((c) => c.steps.length).map((c, i) => ({ name: `${name}#${i}`, ...c }));
};

fs.mkdirSync(dir, { recursive: true });
const cases = count ? generate(Number(what), Number(count)) : JSON.parse(fs.readFileSync(what));
if (new Set(cases.map((c) => c.name)).size !== cases.length) throw new Error("Each session needs a unique name");
const set = count ? what : path.basename(what, ".json");
const ran = await both(cases.map(({ name, in: doc, steps }) => ({ name, in: doc, steps })), set);
const found = new Map();
for (const one of ran) {
	const kind = sort(one);
	if (kind) found.set(one[0].name, [kind, one]);
}
if (!ran.length) throw new Error("No sessions recorded");
const tally = { skipped: cases.length - ran.length, sessions: ran.length, same: ran.length - found.size };
for (const [kind] of found.values()) tally[kind] = (tally[kind] ?? 0) + 1;
console.table([tally]);
console.log(`Focus left the text in ${ran.filter(([, is]) => is.left).length} native sessions.`);
const show = ([kind, [was, is]]) => ({ kind, name: was.name, in: was.in, steps: was.steps, old: was.out, here: is.out, oldHistory: was.history, hereHistory: is.history });
fs.writeFileSync(path.join(dir, `${set}.diff.json`), JSON.stringify([...found.values()].map(show), null, 1));

if (shrink) {
	let left = [...found.values()].filter(([kind]) => kind === "WORDS" || kind === "PARTED").map(([kind, one]) => [kind, one]);
	const short = [];
	for (let round = 0; left.length; round++) {
		const tries = left.map(([, [was]]) => smaller(was));
		const results = new Map((await both(tries.flat(), `${set}.shrink${round}`)).map((one) => [one[0].name, one]));
		const next = [];
		left.forEach(([kind, one], i) => {
			const less = tries[i].map((c) => results.get(c.name)).find((r) => r && sort(r) === kind);
			if (!less) return short.push([kind, one]);
			less[0].name = one[0].name;
			next.push([kind, less]);
		});
		left = next;
		console.log(`round ${round}: ${left.length} still shrinking`);
	}
	fs.writeFileSync(path.join(dir, `${set}.short.json`), JSON.stringify(short.map(show), null, 1));
}
