// The "keys" look of pictures.mjs: every Tab stop, ⇧Tab stop and name of a screen, written the
// same way for both apps.
import * as fs from "node:fs";

/** Presses each way; more than any pictured screen has stops, so each way goes round. */
const PRESSES = 160;

const line = (role, name, states) =>
	[role, JSON.stringify((name ?? "").replace(/\s+/g, " ").trim().slice(0, 80)), ...states].join(" ");

const write = (file, focus, tab, back, tree) =>
	fs.writeFileSync(
		file,
		["# Focus", focus, "# Tab", ...tab, "# Shift+Tab", ...back, "# Tree", ...tree, ""].join("\n"),
	);

export async function oldKeys(page, file) {
	const cdp = await page.context().newCDPSession(page);
	const state = (node) =>
		(node.properties ?? [])
			.filter((p) => ["pressed", "expanded", "checked", "selected", "disabled"].includes(p.name))
			.filter((p) => ["pressed", "checked", "expanded"].includes(p.name) || p.value.value === true || p.value.value === "true")
			.map((p) => `${p.name}=${p.value.value}`);
	const stop = async () => {
		const { result } = await cdp.send("Runtime.evaluate", { expression: "document.activeElement" });
		const { nodes } = await cdp.send("Accessibility.getPartialAXTree", {
			objectId: result.objectId,
			fetchRelatives: false,
		});
		const current = await page.evaluate(() => document.activeElement?.getAttribute("aria-current"));
		const node = nodes[0];
		const role = node.role?.value ?? "?";
		return line(role, role === "RootWebArea" ? "" : node.name?.value, [
			...state(node),
			...(current && current !== "false" ? [`current=${current}`] : []),
		]);
	};
	const walk = async (key) => {
		const stops = [];
		for (let i = 0; i < PRESSES; i++) {
			await page.keyboard.press(key);
			stops.push(await stop());
		}
		return stops;
	};
	const tree = [];
	const { nodes } = await cdp.send("Accessibility.getFullAXTree");
	const byId = new Map(nodes.map((n) => [n.nodeId, n]));
	const visit = (node) => {
		const role = node.role?.value;
		if (!node.ignored && !["generic", "none", "InlineTextBox", "RootWebArea"].includes(role)) {
			tree.push(line(role, node.name?.value, state(node)));
		}
		for (const id of node.childIds ?? []) if (byId.has(id)) visit(byId.get(id));
	};
	visit(nodes[0]);
	// Where the screen's steps left the keyboard.
	const focus = await stop();
	const tab = await walk("Tab");
	const back = await walk("Shift+Tab");
	write(file, focus, tab, back, tree);
}

/** The script events after a screen's steps, and the `--tree-at` marks that read each stop. */
export function nativeKeySteps(last) {
	const events = [];
	const marks = [];
	let t = last;
	const at = () => (t = Number((t + 0.05).toFixed(3)));
	const mark = (name) => {
		events.push({ t: at(), type: "mark", name });
		marks.push(`mark:${name}`);
	};
	t += 1;
	mark("start");
	for (const [way, shift] of [["tab", false], ["back", true]]) {
		for (let i = 0; i < PRESSES; i++) {
			events.push({ t: at(), type: "key", name: "Tab", shift });
			mark(`${way}${i}`);
		}
	}
	return { events, at: marks.join(",") };
}

// Rune's element list includes hidden text and omits current and toggle state.
// Walk the same AccessKit tree the app sends to the screen reader.
export function nativeKeys(tree, file) {
	const read = (i) => JSON.parse(fs.readFileSync(tree.replace(/json$/, `${i}.json`), "utf-8")).accessibility;
	function* walk(node) {
		yield node;
		for (const child of node.children ?? []) yield* walk(child);
	}
	const roles = {
		"text-input": "textbox",
		"multiline-text-input": "textbox",
		"editable-combo-box": "combobox",
		"combo-box": "combobox",
		"menu-item": "menuitem",
		"check-box": "checkbox",
		"radio-button": "radio",
		"default-button": "button",
		label: "StaticText",
	};
	const describe = ({ role, name, states = [], current }) => {
		role = roles[role] ?? role;
		const toggle = role === "button" ? "pressed" : "checked";
		const flags = {
			checked: `${toggle}=true`,
			unchecked: `${toggle}=false`,
			mixed: `${toggle}=mixed`,
			expanded: "expanded=true",
			collapsed: "expanded=false",
			selected: "selected=true",
			disabled: "disabled=true",
		};
		const values = states.map((s) => flags[s]).filter(Boolean);
		if (current) values.push(`current=${current}`);
		return line(role, name, values);
	};
	const stop = (i) => {
		for (const node of walk(read(i))) if (node.states?.includes("focused")) return describe(node);
		return "nothing";
	};
	const stops = (from) => Array.from({ length: PRESSES }, (_, i) => stop(from + i));
	write(
		file,
		stop(0),
		stops(1),
		stops(1 + PRESSES),
		[...walk(read(0))].filter((n) => n.role !== "generic-container" || n.name).map(describe),
	);
}
