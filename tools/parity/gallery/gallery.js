// The old side of applications/native/src/design/gallery.rs, section for section.
const el = (cls, attrs = "", inner = "") => `<div class="${cls}" ${attrs}>${inner}</div>`;
const style = (css, inner = "") => el("", `style="${css}"`, inner);
const col = (gap, inner, css = "") => el("g-col", `style="gap: ${gap}; ${css}"`, inner);
const row = (gap, inner, cls = "", css = "") => el(`g-row ${cls}`, `style="gap: ${gap}; ${css}"`, inner);
const name = (words, width = "") => el("g-name", width && `style="width: ${width}"`, words);
const spaces = [1, 2, 3, 4, 5, 6, 7, 8, 9];

const colours = [
	"canvas", "surface", "sunk", "ink", "ink-2", "ink-3", "line", "line-strong", "accent",
	"accent-soft", "accent-edge", "need", "need-wash", "need-edge", "hit", "live", "wait", "mark",
	"mark-line", "diff-out", "diff-out-ink", "diff-in", "diff-in-ink", "scrim", "glass", "glass-edge",
	"glass-hi",
];
const SAMPLE = "Sphinx of black quartz, judge my vow 0123456789";
const sample = (words, font) =>
	row("var(--sp-4)", name(words, "100px") + style(`font: ${font}`, SAMPLE), "g-mid");
const square = (token) =>
	col("var(--sp-1)", el("g-square", `style="border-radius: var(--${token})"`) + name(token));
const card = (token) => el("g-card", `style="box-shadow: var(--${token})"`, token);

const sections = [
	["Colours", () => {
		const lines = [];
		for (let i = 0; i < colours.length; i += 7) {
			const cell = (token) =>
				col("var(--sp-1)", el("g-swatch", `style="background: var(--${token})"`) + name(token));
			lines.push(row("var(--sp-3)", colours.slice(i, i + 7).map(cell).join("")));
		}
		return col("var(--sp-3)", lines.join(""));
	}],
	["Spacing", () =>
		col("var(--sp-1)", spaces.map((n) => {
			const bar = style(`width: var(--sp-${n}); height: 8px; background: var(--accent)`);
			return row("var(--sp-3)", name(`sp-${n}`, "60px") + bar, "g-mid", "height: 20px");
		}).join(""))],
	["Shape", () =>
		col("var(--sp-3)",
			row("var(--sp-5)", square("r-sm") + square("r") + square("r-lg")) +
			col("var(--sp-1)", style("width: var(--w-queue); height: 8px; background: var(--line-strong)") + name("w-queue")) +
			col("var(--sp-1)", el("g-measure", "", "A line of reading is never wider than the measure, so that the eye finds the start of the next one without losing its place.") + name("w-measure")))],
	["Elevation", () =>
		row("var(--sp-7)", card("sh-1") + card("sh-2") + card("sh-3"), "", "padding-bottom: var(--sp-7)")],
	["Glass and scrim", () => {
		const stripes = ["accent", "need", "wait", "ink", "diff-out-ink", "live"]
			.map((c, i) => style(`position: absolute; left: ${16 + 52 * i}px; width: 24px; height: 130px; background: var(--${c})`))
			.join("");
		return el("g-glass", "", stripes + el("g-pane", "", "glass, blur, edge, hi") + el("g-hi") + el("g-under") + el("g-scrim", "", "scrim"));
	}],
	["Motion", () =>
		row("var(--sp-4)", el("g-tap", "", "Point here") + style("font: var(--t-data)", "dur-tap 120ms, ease cubic-bezier(0.2, 0, 0, 1)"), "g-mid")],
	["Type", () => {
		const styles = ["title", "lead", "body", "strong", "label", "meta", "metric", "data"];
		return col("var(--sp-2)",
			styles.map((s) => sample(`t-${s}`, `var(--t-${s})`)).join("") +
			style("font: var(--t-meta); color: var(--ink-3)", '"Space Grotesk", system-ui, -apple-system, sans-serif') +
			style("font: var(--t-data); color: var(--ink-3)", '"Space Mono", ui-monospace, SFMono-Regular, monospace'));
	}],
	["Weights", () =>
		col("var(--sp-2)", [400, 500, 550, 600, 700].map((w) => sample(w, `${w} 15px/24px var(--font-ui)`)).join(""))],
];

// The controls, with the old app's own classes. The ids are the native keys.
const btn = (id, cls, words, attrs = "") =>
	`<button type="button" id="${id}" class="btn ${cls}" ${attrs}>${words}</button>`;
const line = (inner) => el("g-line", "", inner);
const buttons = (prefix, off) =>
	line([["plain", "", "Button"], ["accent", "btn--accent", "Approve"], ["huddle", "btn--huddle", "Huddle"], ["leave", "btn--leave", "Leave"]]
		.map(([name, cls, words]) => btn(`${prefix}-${name}`, cls, words, off))
		.join(""));
const within = (cls, inner) => el(cls, `style="display: contents"`, inner);
const pressed = (cls, id, words, on) =>
	`<button type="button" id="${id}" class="${cls}" aria-pressed="${on}">${words}</button>`;
const fact = (id, words, on) =>
	`<button type="button" id="${id}" class="fact-switch" role="switch" aria-checked="${on}"><span class="fact-knob"></span>${words}</button>`;
const select = (id, chosen) =>
	`<select id="${id}" class="in">${["day", "week", "month"].map((o) => `<option ${o === chosen ? "selected" : ""}>${o}</option>`).join("")}</select>`;
const area = (id, placeholder, value = "", cls = "") =>
	`<textarea id="${id}" class="fld-in ${cls}" rows="1" placeholder="${placeholder}">${value}</textarea>`;
const controls = () =>
	`<div id="controls" class="g-col" style="gap: var(--sp-4)">${[
		buttons("c-btn", ""),
		buttons("c-off", "disabled"),
		line(
			within("tbox-acts", btn("c-small", "", "Small") + btn("c-small-accent", "btn--accent", "Save")) +
				within("composer-row", btn("c-composer", "btn--accent", "Send", 'style="margin: 0"') +
					btn("c-record", "composer-record", "Record", 'aria-pressed="false" style="margin: 0"') +
					btn("c-record-on", "composer-record", "Stop", 'aria-pressed="true" style="margin: 0"')) +
				within("in-row", btn("c-row-btn", "", "In a row")) +
				within("chg-f", btn("c-change", "btn--accent", "Apply")),
		),
		line(pressed("tool", "c-tool", "Use", false) + pressed("tool", "c-tool-on", "Comment", true)),
		`<div class="seg" role="group">${pressed("", "c-seg", "find", false) + pressed("", "c-seg-on", "ask", true) + pressed("", "c-seg-last", "both", false)}</div>`,
		el("chips", "", pressed("", "c-chip", "Monday", false) + pressed("", "c-chip-on", "Tuesday", true) + pressed("", "c-chip-last", "Wednesday", false)),
		line(fact("c-switch", "Mentions of you", false) + fact("c-switch-on", "Replies to you", true)),
		el("g-inputs", "",
			`<input id="c-in" class="in" placeholder="Search people or teams">` +
			`<input id="c-in-filled" class="in" value="Ada Lovelace">` +
			`<input id="c-time" class="in in--time" value="08:00">` +
			select("c-select", "week") +
			el("in-row", "", `<input id="c-row-in" class="in" placeholder="Add a person">` + btn("c-row-add", "", "Add")) +
			area("c-grow-one", "Reply", "", "fld-in--one") +
			area("c-grow", "Say what is wrong", "A first line.\nA second line.\nA third line, and the box grows.")),
		el("g-field", "", el("field", "",
			el("field-l", "", "Tell me when") +
			el("field-c", "", select("c-field-select", "day") + el("field-h", "", "Things that happen count anywhere you can see.")))),
		line(`<button type="button" id="c-link" class="tbox-more">Show all 12</button><kbd>Tab</kbd><kbd>esc</kbd><code>npm run test</code>`),
		`<div id="c-text" style="font: var(--t-body)">Select these words to see the highlight.</div>`,
	].join("")}</div>`;
sections.push(["Controls", controls]);

// The icons and small marks, the svgs as the old .tsx files write them.
const keyed = (id, inner) => `<span id="${id}" class="g-icon">${inner}</span>`;
const svg = (view, size, attrs, inner) => `<svg ${size} viewBox="0 0 ${view} ${view}" ${attrs} aria-hidden="true">${inner}</svg>`;
const sized = (n) => `width="${n}" height="${n}"`;
const stroke = (width, more = 'stroke-linecap="round" stroke-linejoin="round"') => `fill="none" stroke="currentColor" stroke-width="${width}" ${more}`;
const NEEDS = {
	input: '<circle cx="8" cy="8" r="6.6"/><path d="M6.2 6.3a1.85 1.85 0 1 1 2.7 1.65c-.55.3-.9.65-.9 1.3"/><circle cx="8" cy="11.3" r="0.6" fill="currentColor"/>',
	review: '<path d="M1.5 8s2.4-4.3 6.5-4.3S14.5 8 14.5 8s-2.4 4.3-6.5 4.3S1.5 8 1.5 8z"/><circle cx="8" cy="8" r="1.8"/>',
};
const need = (kind) => `<span class="need">${svg(16, sized(14), stroke(1.5), NEEDS[kind])}</span>`;
const dotAt = (y) => `<circle cx="2.75" cy="${y}" r="0.9" fill="currentColor" stroke="none"/>`;
const FORMATS = {
	heading: '<path d="M3.5 3v10M12.5 3v10M3.5 8h9"/>',
	list: `<path d="M6.5 4h7.5M6.5 8h7.5M6.5 12h7.5"/>${dotAt(4)}${dotAt(8)}${dotAt(12)}`,
	checklist: '<rect x="1.75" y="2.25" width="4" height="4" rx="1"/><path d="M2.9 4.3l.8.8 1.3-1.5"/><rect x="1.75" y="9.75" width="4" height="4" rx="1"/><path d="M8.5 4.25h5.5M8.5 11.75h5.5"/>',
	table: '<rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5"/><path d="M1.75 6.5h12.5M6.25 2.75v10.5M10.25 2.75v10.5"/>',
	quote: '<path d="M3 3v10M6.5 5h7.5M6.5 8h7.5M6.5 11h4.5"/>',
	code: '<path d="M5.5 4.5L2 8l3.5 3.5M10.5 4.5L14 8l-3.5 3.5"/>',
	bold: '<path d="M4.5 2.75h4.25a2.6 2.6 0 0 1 0 5.2H4.5zM4.5 7.95h5a2.65 2.65 0 0 1 0 5.3h-5z" stroke-width="1.9"/>',
	italic: '<path d="M7 2.75h5.5M3.5 13.25H9M9.75 2.75l-3.5 10.5"/>',
	link: '<path d="M6.9 9.1a2.6 2.6 0 0 0 3.7 0l2.1-2.1a2.6 2.6 0 0 0-3.7-3.7l-.7.7M9.1 6.9a2.6 2.6 0 0 0-3.7 0L3.3 9a2.6 2.6 0 0 0 3.7 3.7l.7-.7"/>',
	mention: '<text x="8" y="12" text-anchor="middle" font-size="13" font-weight="600" fill="currentColor" stroke="none">@</text>',
};
const THINGS = {
	document: '<path d="M4 1.75h5.5l2.5 2.5v10H4zM9.5 1.75v2.5H12"/>',
	app: '<rect x="1.75" y="2.75" width="12.5" height="10.5" rx="1.5"/><path d="M1.75 5.75h12.5M4 4.25h.01M5.75 4.25h.01"/>',
	question: '<path d="M6 6.2a2 2 0 1 1 2.9 1.8c-.6.3-.9.7-.9 1.4"/><circle cx="8" cy="12" r="0.6" fill="currentColor"/>',
	review: NEEDS.review,
};
const path = (d, width, more = "") => `<path d="${d}" ${stroke(width, more)}/>`;
const ROUND = 'stroke-linecap="round" stroke-linejoin="round"';
const wait = '<svg class="nd-wait" viewBox="0 0 18 8" aria-hidden="true"><path d="M1 4h12" stroke-dasharray="2 3"/><path d="M12 1l4 3-4 3"/></svg>';
const others = [
	["m-chevron", `<span class="team-btn" style="display: contents">${svg(12, "", "", path("M3 4.5l3 3 3-3", 1.4, ROUND))}</span>`],
	["m-bubble", `<span style="display: flex; color: var(--ink-2)">${svg(16, sized(14), stroke(1.4, ""), '<path d="M3 2.5h10a1 1 0 0 1 1 1v6.5a1 1 0 0 1-1 1H7.5L4.5 14v-3H3a1 1 0 0 1-1-1V3.5a1 1 0 0 1 1-1z" stroke-linejoin="round"/>')}</span>`],
	["m-team", svg(14, 'class="doc-ic"', "", path("M5 6.2a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM1.5 12c0-2 1.6-3.5 3.5-3.5S8.5 10 8.5 12M9.6 6.4a1.7 1.7 0 1 0 0-3.4M10.4 8.6c1.3.3 2.1 1.6 2.1 3.4", 1.1, 'stroke-linecap="round"'))],
	["m-document", svg(14, 'class="doc-ic"', "", path("M3 1.5h5l3 3v8H3z M8 1.5v3h3", 1.1, 'stroke-linejoin="round"'))],
	["m-archive", `<span style="display: flex; color: var(--ink-3)">${svg(14, 'class="nrow-act-ic"', "", path("M2 3h10v2.2H2zM3 5.2v6.3h8V5.2M5.5 7.8h3", 1.15, ROUND))}</span>`],
	["m-bell", `<span class="bell" style="display: contents">${svg(16, "", "", path("M4 11V7a4 4 0 0 1 8 0v4l1 1.5H3zM6.5 14h3", 1.3, ROUND))}</span>`],
	...Object.entries(THINGS).map(([name, inner]) => [`m-thing-${name}`, svg(16, `class="att-ic" ${sized(14)} style="margin: 0"`, stroke(1.3), inner)]),
	["m-wait", wait],
];
const chip = (id, cls, words) => keyed(id, `<span class="chip ${cls}">${words}</span>`);
const FACES = [["person", "avatar--human", "FO"], ["claude", "avatar--claude", "CL"], ["codex", "avatar--codex", "CX"], ["other", "avatar--gemini", "GE"]];
const SIDES = [["26", "", ""], ["22", "cm-av", ""], ["40", "", "who-title"]];
const nd = (id, mark, title, words, { cls = "", pressed = false, inside = "", away = [], kids = 0 } = {}) =>
	`<button type="button" id="${id}" class="nd ${cls}" aria-pressed="${pressed}"><span class="nd-mark">${mark}</span><span class="nd-text"><span class="nd-name">${title}</span><span class="nd-sub">${words}${inside}</span>${away.map((a) => `<span class="nd-away">${wait}${a}</span>`).join("")}</span>${kids ? `<span class="nd-kids">${kids} ›</span>` : ""}</button>`;
const inside = (kind, n) => `<span class="nd-in">${need(kind)}${n}</span>`;
const marks = () =>
	`<div id="marks" class="g-col" style="gap: var(--sp-4)">${[
		line([
			keyed("m-need-input", need("input")),
			keyed("m-need-review", need("review")),
			keyed("m-need-row", `<span class="nrow-mark" style="display: contents">${need("input")}</span>`),
			keyed("m-need-att", `<span class="att" style="display: contents">${need("review")}</span>`),
			keyed("m-need-inside-input", `<span class="nd-in">${need("input")}</span>`),
			keyed("m-need-inside-review", `<span class="nd-in">${need("review")}</span>`),
		].join("")),
		line(Object.entries(FORMATS).map(([name, inner]) =>
			keyed(`m-${name}`, `<span style="display: flex; font: var(--t-label); color: var(--ink-2)">${svg(16, sized(16), stroke(1.4), inner)}</span>`)).join("")),
		line(others.map(([id, inner]) => keyed(id, inner)).join("")),
		line([
			keyed("m-meta", '<span class="meta">Ada · 09:12</span>'),
			chip("m-chip", "", "Plain"),
			chip("m-chip-flag", "chip--flag", "Needs review"),
			chip("m-chip-quiet", "chip--quiet", "Thread"),
			chip("m-chip-app", "chip--app", "App"),
			'<button type="button" id="m-chip-button" class="chip chip--quiet">Document</button>',
		].join("")),
		line(SIDES.flatMap(([side, cls, wrap]) => FACES.map(([name, face, who]) =>
			keyed(`m-${name}-${side}`, `<span class="${wrap}" style="display: contents"><span class="avatar ${face} ${cls}">${who}</span></span>`))).join("")),
		line(["", "live", "wait", "done"].map((k) => keyed(`m-dot${k && `-${k}`}`, `<span class="dot ${k && `dot--${k}`}"></span>`)).join("")),
		line([["mine", "1"], ["agent", "A"], ["done", "2"]].map(([k, mark]) => keyed(`m-pin-${k}`, `<span class="qa-mark pin--${k}">${mark}</span>`)).join("")),
		`<div class="g-col" style="gap: var(--sp-2); width: 320px; align-items: stretch">${[
			nd("n-open", "○", "Write the launch note", "Ada · to do"),
			nd("n-running", '<span class="avatar nd-av">AL</span>', "Draft the pricing page and check every number on it", "Claude is on it · 2 docs"),
			nd("n-need", need("input"), "Pick the plan names", "Needs input", { inside: inside("input", 2) + inside("review", 1), away: ["after Write the launch note", "Publish comes after"], kids: 3 }),
			nd("n-head", "◐", "Launch", "2 of 5 done", { cls: "nd--head", kids: 5 }),
			nd("n-done", "✓", "Choose the colours", "Done", { cls: "nd--done" }),
			nd("n-stopped", "■", "Old landing page", "Stopped"),
			nd("n-path", "◐", "Website", "1 of 3 done", { cls: "nd--head nd--path" }),
			nd("n-pressed", "○", "Write the launch note", "Ada · to do", { pressed: true }),
			nd("n-more", "✓", "4 earlier, done", "Show them", { cls: "nd--more" }),
		].join("")}</div>`,
		// The arrows are set once the chips are laid out, as Shift.tsx `Graph` does.
		`<div id="m-graph" style="width: 700px; align-self: flex-start"><div class="mp"><svg class="waits" aria-hidden="true"><defs><marker id="wait-end" viewBox="0 0 8 8" refX="6" refY="4" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M1 1l5 3-5 3" fill="none" stroke="context-stroke" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></marker></defs></svg><div class="st-kids st-kids--first">${[
			`<div class="st-kid"><div class="st">${nd("g-price", "✓", "Set the price", "Done", { cls: "nd--done" })}</div></div>`,
			`<div class="st-kid"><div class="st">${nd("g-page", "◐", "Build the page", "1 of 2 done")}<div class="st-kids">${[
				nd("g-copy", "○", "Write the words", "to do"),
				nd("g-check", "○", "Check the numbers", "to do"),
			].map((chip) => `<div class="st-kid"><div class="st">${chip}</div></div>`).join("")}</div></div></div>`,
		].join("")}</div></div></div>`,
	].join("")}</div>`;
sections.push(["Marks", marks]);

// ?look=Dark: the choice the native buttons make.
const chosen = new URLSearchParams(location.search).get("look") ?? "Like this computer";
const dark = chosen === "Dark" || (chosen === "Like this computer" && matchMedia("(prefers-color-scheme: dark)").matches);
document.documentElement.dataset.mode = dark ? "dark" : "light";

const looks = ["Light", "Dark", "Like this computer"]
	.map((look) => el("g-look", `aria-pressed="${look === chosen}"`, look))
	.join("");
// What floats over a page: the old classes, as the old .tsx files nest them.
const STRIPES = ["accent", "need", "wait", "diff-out-ink"];
const stage = (id, width, height, floating) => {
	const stripes = Array.from({ length: 12 }, (_, i) =>
		`<div class="g-stripe" style="left: ${20 + 96 * i}px; background: var(--${STRIPES[i % 4]})"></div>`).join("");
	const line = "Behind the glass there is text that the blur softens. ".repeat(3);
	const behind = el("g-behind", "", Array(Math.ceil(height / 24)).fill(line).join("\n"));
	return `<div id="${id}" class="g-stage" style="width: ${width}px; height: ${height}px">${stripes}${behind}${floating}</div>`;
};
// For what is not glass: a bare patch of page.
const patch = (id, width, height, inner) =>
	`<div id="${id}" class="g-stage" style="width: ${width}px; height: ${height}px">${inner}</div>`;
const anchor = (left, top, width, height, inner) =>
	`<div class="g-anchor" style="left: ${left}px; top: ${top}px; width: ${width}px; height: ${height}px">${inner}</div>`;
const teamRow = (id, name, count, on) =>
	`<button type="button" id="${id}" class="team-row" role="menuitem" aria-current="${on}"><span class="team-mark">${on ? "✓" : ""}</span><span class="team-name">${name}</span><span class="team-n">${count}</span></button>`;
const teamMenu = `<div class="team-menu" role="menu">${[
	["All teams", "12 tasks", true],
	["Design", "4 tasks", false],
	["A team with a very long name that has to go on to a second line", "1 task", false],
].map((t, i) => teamRow(`s-team-${i}`, ...t)).join("")}</div>`;
const forMenu = `<div class="team-menu for-menu" role="menu">${teamRow("s-for-0", "Everyone", "all agents get it", false)}${teamRow("s-for-1", "Design", "agents marked Design", true)}<p class="for-note">Which agents get it as they work. People can read every document either way.</p></div>`;
const dialog = (problem) =>
	`<div class="dlg-back" style="padding-top: ${560 * 0.08}px"><button type="button" class="dlg-scrim" tabindex="-1"></button><dialog open class="dlg"><form onsubmit="return false">` +
	`<header class="dlg-h"><h3>Add a plugin</h3><p>Its agents, skills and pages join the team it is added for.</p></header>` +
	`<div class="dlg-b">${el("field", "", el("field-l", "", "Where") + el("field-c", "", `<input id="${problem ? "s-dialog-where-2" : "s-dialog-where"}" class="in" placeholder="A folder or a repository">` + `<span class="meta">The folder the plugin is in.</span>`))}</div>` +
	(problem ? `<p class="composer-problem">${problem}</p>` : "") +
	`<footer class="dlg-f"><span class="dlg-aside"><button type="button" id="${problem ? "s-quiet-2" : "s-quiet"}" class="dlg-quiet">Remove this plugin</button></span>` +
	`<button type="button" id="${problem ? "dialog-cancel-2" : "dialog-cancel"}" class="btn">Cancel</button><button type="submit" id="${problem ? "dialog-done-2" : "dialog-done"}" class="btn btn--accent">Add</button></footer></form></dialog></div>`;
const reject = (id, value) =>
	anchor(20, 8, 480, 40,
		`<div class="reject" role="dialog"><label class="reject-h" for="${id}">Why are you rejecting this?</label><textarea id="${id}" rows="4" placeholder="What is wrong, and what should happen instead…">${value}</textarea>` +
		`<p class="reject-to">Goes back to Ada and the session that raised this review.</p><div class="reject-act"><button type="button" class="btn">Cancel</button><button type="button" class="btn btn--accent" ${value ? "" : "disabled"}>Reject and send</button></div></div>`);
const PEOPLE = [
	["avatar--claude", "CL", "Claude for Ada", "Writes and checks pages", "2 tasks"],
	["avatar--human", "FO", "Finn Olsen", "Design", "free"],
	["avatar--codex", "CX", "Codex for Finn with a very long name", "Reviews everything that is about to leave the house, twice", "11 tasks"],
];
const picker = (prefix, head, keys, inline) =>
	`<div class="picker${inline ? " picker--inline" : ""}" role="listbox"><div class="picker-head"><span>${head}</span><span>agents and people, same list</span></div>` +
	PEOPLE.map(([face, who, name, what, load], i) =>
		`<button type="button" id="${prefix}-${i}" class="picker-row" role="option" aria-selected="${i === 1}"><span class="avatar ${face}">${who}</span><span><span class="picker-name">${name}</span><span class="picker-what">${what}</span></span><span class="picker-load">${load}</span></button>`).join("") +
	(keys ? `<div class="picker-foot"><span><kbd>↑↓</kbd> choose</span><span><kbd>↵</kbd> ${keys[0]}</span><span><kbd>esc</kbd> ${keys[1]}</span></div>` : "") + "</div>";
const contents = (words) => style("padding: var(--sp-4); font: var(--t-body)", words);
const hint = (width, words, acts) =>
	`<div class="g-tk-main tk-main" style="position: absolute; left: 20px; top: 20px; width: ${width}px"><div class="hint"><span>${words}</span><span class="hint-acts">${acts}</span></div></div>`;
const failed = (id, what, why) =>
	anchor(20, 12, 420, 60, `<div class="failed" role="alert"><span>${what} did not load.<span class="failed-why">${why}</span></span><button type="button" id="${id}" class="tbox-more">Try again</button></div>`);
const small = (id, words) => btn(id, "btn--accent", words);

const surfaces = () =>
	`<div id="s-all" class="g-col" style="gap: var(--sp-4)">${[
		stage("s-menu", 320, 220, anchor(20, 8, 280, 36, teamMenu)),
		stage("s-for", 380, 220, anchor(20, 8, 200, 26, forMenu)),
		stage("s-dialog", 900, 560, dialog("")),
		stage("s-dialog-problem", 900, 560, dialog("No plugin was found in that folder.")),
		stage("s-reject", 520, 380, reject("reject-reason", "")),
		stage("s-reject-filled", 520, 380, reject("reject-reason-2", "The numbers on the second page are from last year, so the totals do not add up.")),
		stage("s-picker", 420, 300, anchor(20, 20, 380, 260, picker("s-who", "Hand off", ["hand off", "keep it"], false))),
		stage("s-picker-inline", 500, 260, anchor(20, 20, 460, 220, picker("s-at", "Mention", undefined, true))),
		stage("s-pal", 900, 300, `<div class="pal-back" style="padding-top: ${300 * 0.12}px"><div class="pal" role="dialog">${contents("What the palette holds.")}</div></div>`),
		stage("s-notes", 640, 180, anchor(0, 0, 240, 180, `<div class="notes" role="dialog">${contents("What the notifications hold.")}</div>`)),
		stage("s-pop", 360, 140, `<div class="pop" style="left: 30px; top: 20px">${contents("What a pin holds.")}</div>`),
		stage("s-icons", 300, 120, anchor(0, 0, 300, 120, `<div class="icon-pick" role="dialog">${Array(10).fill(`<button type="button" style="background: var(--sunk)"></button>`).join("")}</div>`)),
		stage("s-link", 420, 140, `<input id="s-link-field" class="lnk-url doc-link-box" placeholder="Paste or type a link…">`),
		patch("s-hint", 760, 90, hint(720, "Ada has no instructions yet. They are a document: who it is and how it should work.", small("s-hint-act", "Write its instructions"))),
		patch("s-hint-skip", 460, 140, hint(420, "A shorter window, so the words go on to more lines and the buttons stay whole.", small("s-hint-set", "Set it up") + `<button type="button" id="s-hint-skip-it" class="hint-skip">Not now</button>`)),
		patch("s-failed", 460, 80, failed("failed-retry", "This task", "The server did not answer.")),
		patch("s-failed-tried", 460, 80, failed("failed-retry-2", "This document", "Tried again just now. It was deleted.")),
	].join("")}</div>`;
sections.push(["Surfaces", surfaces]);

// design/gallery.rs content_states: the old markup of RichText, Msg, the cards, Loop and Apps.
const rich = (blocks) => blocks.map(([kind, inner]) => kind === "list" ? `<ul class="msg-list">${inner.map((i) => `<li>${i}</li>`).join("")}</ul>` : `<p class="${kind === "quote" ? "quote" : "msg-para"}">${inner}</p>`).join("");
const lnk = (href, words) => `<a class="lnk" href="${href}">${words}</a>`;
const RICH = rich([
	["para", `Went with <strong>Your first bill</strong>, <em>for now</em>, see <code>proration.ts</code> and ${lnk("https://x.co/p", "the page")}. <strong>@Maya Chen</strong>, sign in under ${lnk("/people/me", "Agent programs")}.`],
	["para", "Two things:"],
	["list", ["one <strong>bold</strong> <code>code</code> item", "a second item that is long enough to go on to a second line in a narrow box, so the indent shows"]],
	["quote", "said so, <em>quietly</em>, in a quote that also goes on to a second line when the box is narrow"],
	["para", "After the quote: <strong>*a</strong> b*, <strong><code>x</code></strong>, 😀 Zürich 路."],
]);
// `***a** b*` is, as old parseRich reads it, bold `*a` and then ` b*`.
const LONG = rich([["para", `Supercalifragilisticexpialidocious_proration_engine_configuration_value and ${lnk("https://example.com/a", "a link")} after <code>an_extremely_long_code_word_that_cannot_break_anywhere_at_all</code>`]]);
const shown = (id, width, inner, css = "") => `<div id="${id}" style="display: flex; flex-direction: column; width: ${width}px; background: var(--canvas); ${css}">${inner}</div>`;
const body = (inner) => `<div class="msg-body">${inner}</div>`;
// A message body by itself, without the room it keeps from the name above it.
const alone = (inner) => `<div class="msg-body" style="margin-top: 0">${inner}</div>`;
const para = (words) => `<p class="msg-para">${words}</p>`;
const avatarOf = (face, who) => `<span class="avatar avatar--${face}">${who}</span>`;
const msg = (face, who, name, about, at, open, words, key) =>
	`<article class="msg">${open ? `<button type="button" class="msg-avatar" id="${key}-avatar" aria-label="Open ${name}" tabindex="-1">${avatarOf(face, who)}</button>` : avatarOf(face, who)}<div><div class="msg-who">${open ? `<button type="button" class="msg-name msg-name--link" id="${key}-name">${name}</button>` : `<span class="msg-name">${name}</span>`}${about && `<span class="meta">${about}</span>`}<span class="meta">${at}</span></div>${body(words)}</div></article>`;
const chipOf = (kind, words) => `<span class="chip ${kind}">${words}</span>`;
const question = (answered) => {
	const prefix = answered ? "c-done" : "c-opt";
	const opt = (key, label, pressed, by) => `<button type="button" class="opt" id="${prefix}-${key}" aria-pressed="${pressed}"${answered ? " disabled" : ""}><b>${label}</b>${by ? `<span>chosen by ${by}</span>` : ""}</button>`;
	return `<div class="card"><div class="card-head">${answered ? chipOf("chip--quiet", "Answered") : chipOf("chip--flag", "Needs input")}</div><p class="card-q">Which plan should the first bill use?</p><div class="card-why">${para("Both are built. <strong>Monthly</strong> is what the page says today.")}<ul class="msg-list"><li>it can change later</li></ul></div><div class="card-opts">${opt("a", "Monthly", false)}${opt("b", "Yearly", true, answered && "Finn Olsen")}${opt("c", "Ask the three customers who are on the old plan first", false)}</div></div>`;
};
const review = (theirs, title, owner, parts, foot) => `<div class="review${theirs ? " review--theirs" : ""}"><div class="review-head">${chipOf("chip--quiet", "Review")}<span class="review-what">${title}</span><span class="review-owner">${owner}</span></div>${parts}<div class="review-foot">${foot}</div></div>`;
const FIRST = `<p class="review-first">The totals on page two now come from the same rows as the summary, so they agree.</p>`;
const told = `${avatarOf("human", "FO")}Finn Olsen · told 09:10`;
const look = (id, accent) => `<button type="button" class="btn${accent ? " btn--accent" : ""}" id="${id}">Look at it</button>`;
const note = (words) => `<span class="review-note">${words}</span>`;
const needSvg = {
	input: `<circle cx="8" cy="8" r="6.6"/><path d="M6.2 6.3a1.85 1.85 0 1 1 2.7 1.65c-.55.3-.9.65-.9 1.3"/><circle cx="8" cy="11.3" r="0.6" fill="currentColor"/>`,
	review: `<path d="M1.5 8s2.4-4.3 6.5-4.3S14.5 8 14.5 8s-2.4 4.3-6.5 4.3S1.5 8 1.5 8z"/><circle cx="8" cy="8" r="1.8"/>`,
};
const loopNeed = (kind) => `<span class="need"><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">${needSvg[kind]}</svg></span>`;
const loop = (rows) => `<div class="loop">${rows.map(([mark, what, kind, rest]) => `<div class="loop-row"><span class="loop-mark">${mark}</span><span class="loop-text"><span class="loop-what">${what}</span><span class="loop-why"><b>${kind}</b> ${rest}</span></span></div>`).join("")}</div>`;
const WHY = loop([
	[loopNeed("input"), "Which plan the first bill uses", "Decision", "· waits for an answer · asked Ada"],
	["◆", "Bill monthly", "Decision", "· Ada, in the thread"],
	["✓", "Trials are 14 days", "Assumption", "· held · read in the settings"],
	["✗", "Nobody pays yearly", "Assumption", "· did not hold · one customer does, found in the export of last month's payments"],
	["○", "Cards only", "Assumption", "· not checked yet · will ask"],
]);
const DONE = loop([
	["✓", "The totals match the rows", "Checks itself", "· billing test passes"],
	["✗", "The page fits a narrow window", "Checks itself", "· screenshots at two widths"],
	[loopNeed("review"), "The words read well", "A person reviews", "· Finn reads it"],
	["○", "Nothing else changed", "Checks itself", "· the diff"],
]);
const WHY_HEAD = `<h3>Decisions and assumptions <span>1 held · 1 not checked yet · 1 did not hold</span></h3>`;
const closeHead = (title) => `<h3>${title} <span>3 check themselves · 1 needs a review</span></h3>`;
const task = (inner) => `<div class="tk-main"><div class="tk-part">${inner}</div></div>`;
const made = (id, title, chip, line, open, inline) => `<button type="button" id="${id}" class="made${inline ? " made--inline" : ""}"><span class="made-head"><span class="made-title">${title}</span>${chip === "App" ? chipOf("chip--app", "App") : chipOf("chip--quiet", "Document")}</span>${line ? `<span class="made-line">${line}</span>` : ""}<span class="made-open">${open}</span></button>`;
const pane = (id, width, title, inner) => shown(id, width, `<aside class="app-pane" style="height: 220px">${`<header class="app-pane-head">${chipOf("chip--app", "App")}<h3>${title}</h3><button type="button" class="tool">Open as a page</button><button type="button" class="tool">Close</button></header>`}${inner}</aside>`);
const inBlock = (inner) => `<div>${inner}</div>`;
const content = () =>
	`<div class="g-col" style="gap: var(--sp-4)">${[
		shown("c-rich", 560, alone(RICH)),
		shown("c-rich-narrow", 300, alone(RICH)),
		shown("c-rich-long", 300, alone(LONG)),
		shown("c-msg", 560, msg("claude", "CL", "Claude for Ada", "review", "12:04", true, para("I split the bill in two.") + para("The second half is <strong>pro rata</strong>."), "c-said")),
		shown("c-msg-plain", 560, msg("human", "FO", "Finn Olsen", "", "09:10", false, `<p class="msg-para msg-gone">This message was removed.</p>`, "c-plain")),
		shown("c-msg-narrow", 260, msg("human", "FO", "Finnegan Olsen-Haraldsdottir the Third", "", "09:10", true, para("A narrow window, so the words go on to more lines."), "c-long")),
		shown("c-event", 560, `<div class="event"><span>Ada added Finn Olsen · 09:12</span><span class="event-line"></span></div>`),
		shown("c-card", 640, alone(question(false))),
		shown("c-card-answered", 640, alone(question(true))),
		shown("c-card-narrow", 300, alone(`<div class="card"><p class="card-q">A question whose words are Supercalifragilisticexpialidocious_and_more</p><div class="card-opts"><button type="button" class="opt" aria-pressed="true"><b>A long answer that does not wrap</b><span>chosen by someone with a long name</span></button></div></div>`)),
		shown("c-reviews", 640, alone(`<div class="reviews">${review(false, "First bill page", chipOf("chip--flag", "Needs review"), `${FIRST}<div class="review-meta"><span class="review-files">3 files changed</span></div><div class="review-thumb"><div style="height: 100px; background: var(--surface)"></div></div>`, look("c-look", true))}${review(true, "Proration", told, FIRST, look("c-look-theirs") + note("Needs review by Finn"))}${review(true, "Trial length", chipOf("chip--quiet", "Approved"), `<div class="review-body"><p class="meta">What a review's body holds.</p></div>`, look("c-look-done") + note("Ship it."))}</div>`)),
		shown("c-reviews-narrow", 340, alone(`<div class="reviews">${review(false, "A review with a title long enough to wrap", told, FIRST, look("c-look-narrow", true))}</div>`)),
		shown("c-session", 640, `<ul class="session"><li>read layers/billing/proration.ts</li><li>ran npm run test — 214 passed</li><li>a line so long that it has to go on to the next one, as the log of a run often does</li></ul>`),
		shown("c-loop", 760, task(WHY_HEAD + WHY)),
		shown("c-loop-closes", 760, task(closeHead("Done when") + DONE)),
		shown("c-loop-review", 340, `<div class="rev-loop" style="display: block; border: 0; padding: 0">${closeHead("How this closes")}${DONE}</div>`),
		shown("c-made", 640, `${inBlock(made("c-app", "Trial calculator", "App", "Seats and plan to a monthly price", "Open beside →", true))}${inBlock(made("c-app-bare", "An app", "App", "", "Open beside →", true))}${made("c-made-app", "Price calculator", "App", "Seats and plan to a monthly price", "Open beside →")}${made("c-made-doc", "Launch note", "Document", "What changes on Monday", "Open →")}`),
		shown("c-made-narrow", 280, made("c-made-long", "A document with a very long title that has to wrap", "Document", "And a first line that is long as well, so the card grows downwards.", "Open →")),
		pane("c-pane", 420, "Trial calculator", `<p class="app-pane-none">“Launch note” is a document, not an app.</p>`),
		pane("c-pane-failed", 360, "An app with a title too long for the pane's head", `<div class="failed" role="alert"><span>This app did not load.<span class="failed-why">The server did not answer.</span></span><button type="button" class="tbox-more">Try again</button></div>`),
	].join("")}</div>`;
sections.push(["Content", content]);

// The page parts of design/gallery_page.rs, in the classes of Shift, People, Plugins and Composer.
const PAGE_WORD = "Supercalifragilisticexpialidocious_proration_engine_configuration_value";
const PAGE_WHAT = "Writes and checks pages, keeps the numbers right and asks when unsure";
const chipq = (words) => chipOf("chip--quiet", words);
const head = (inner) => `<header class="detail-head">${inner}</header>`;
const h3 = (title, tally) => `<div class="tk-main" style="gap: 0"><h3>${title} <span>${tally}</span></h3></div>`;
const none = (words) => `<p class="tbox-none">${words}</p>`;
const stood = (words) => `<p class="stand">${words}</p>`;
const h1 = (words, cls = "") => `<h1 class="page-title ${cls}">${words}</h1>`;
const crumbs = (label, back, here) =>
	`<nav class="crumbs" aria-label="${label}">${back.map(([id, words]) => `<button type="button" id="${id}">${words}</button>`).join("")}<span aria-current="true">${here}</span></nav>`;
const tbtn = (id, words, cls = "") => `<button type="button" id="${id}" class="btn ${cls}">${words}</button>`;
const more = (id, words) => `<button type="button" id="${id}" class="tbox-more">${words}</button>`;
const sec = (title, sub, inner) => `<section class="tbox-sec"><h4>${title} ${sub && `<span>${sub}</span>`}</h4>${inner}</section>`;
const pairOf = (what, why, cls = "") => `<div class="pair ${cls}"><span class="pair-what">${what}</span><span class="pair-why">${why}</span></div>`;
const run = (who, kind, said, when) =>
	`<div class="tbox-session"><span class="tbox-session__agent">${who}</span><p class="tbox-session__${kind}">${said}</p>${when ? `<span class="tbox-session__when">${when}</span>` : ""}</div>`;
const tbox = (inner) => `<aside class="tbox" aria-label="About this task">${inner}</aside>`;
const boxHead = `<div class="tbox-head"><span class="tbox-name">Draft the pricing page</span><span class="tbox-state">Claude is on it</span></div>`;
const facts = (inner) => `<ul class="tbox-facts">${inner}</ul>`;
const infoBox = () => tbox(
	boxHead +
	`<div class="tbox-acts">${tbtn("p-act", "Following") + tbtn("p-act-go", "Start", "btn--accent") + tbtn("p-act-hold", "Put on hold") + tbtn("p-act-stop", "Stop task")}</div>` +
	facts(`<li>Asked by Ada Lovelace yesterday</li><li class="tbox-wrap">/Users/ada/projects/a-very-long-folder-name/pricing-page</li><li>Came from <button type="button" id="p-link" class="tbox-link">Thread · Plan names and what they cost</button></li>`) +
	sec("Documents", "2 open",
		`<button type="button" id="p-go" class="pair pair--go"><span class="pair-what">Instructions, skills and memory</span><span class="pair-why">3 documents</span></button>` +
		pairOf("Plain fact", "and why it matters") +
		pairOf("Folder not linked", "something that is not there", "pair--off") +
		more("p-more", "Show 2 more, made while working on its parts")) +
	sec("Plugins", "ready-made agents and skills", none("No plugin yet.") + more("p-add", "Add a plugin")) +
	sec("Runs", "",
		run("Claude for Ada", "notes", "Running", "2m ago") +
		run("Codex for Finn", "failure", "The build failed.", "1h ago") +
		run("Claude for Ada", "notes", "Wrote the first draft.") +
		run("Claude for Ada", "empty", "Ended", "3d ago")),
);
const framed = (id, width, height) => shown(id, width,
	`<section class="detail" style="flex: 1; min-height: 0">${head(`${chipq("Task")}<span class="doc-state">Claude is on it</span>`)}<div class="detail-scroll"><article class="tk-page"><div class="tk-main">${h1("Pricing page")}${stood("Claude is writing the first draft.")}<p style="font: var(--t-lead)">A page is a column of what there is to read, with the info box beside it.</p><h3>Parts <span>2 of 5 done</span></h3>${none("Nothing yet.")}</div>${tbox(boxHead + facts("<li>Asked by Ada Lovelace yesterday</li>"))}</article></div></section>`,
	`height: ${height}px`);
const who = (id, face, initials, person, what, now, attrs = "") =>
	`<button type="button" id="${id}" class="who" ${attrs}>${avatarOf(face, initials)}<span class="who-text"><span class="who-name">${person}</span>${what ? `<span class="who-what">${what}</span>` : ""}</span><span class="who-now">${now}</span></button>`;
const plain = (name, now) => `<div class="who who--plain"><span class="who-name">${name}</span><span class="who-now">${now}</span></div>`;
const whoRows = (id, width) => shown(id, width,
	`<div class="crew" style="margin: 0">${who("p-who-a", "human", "AL", "Ada Lovelace", "Design", "2 things wait")}</div>` +
	who("p-who-b", "claude", "CL", "Claude for Ada", PAGE_WHAT, "On the pricing page") +
	who("p-who-off", "gemini", "GE", "A skill that is not installed", "", "comes with the plugin", "disabled") +
	`<div class="adds">${plain("Release notes", "Writes what changed, in plain words") + plain("A service with a very long name that goes on to a second line", "Watches the deploys")}</div>`);
const CHAT = ["mention", "link", "bold", "italic", "list", "quote", "code"];
const DOC = ["heading", "list", "checklist", "table", "quote", "code", "bold", "italic", "link", "mention"];
const INLINE = ["bold", "italic", "link", "mention"];
const fmt = (kinds, { active = "", floating = false, id = "" } = {}) =>
	`<div class="fmt ${floating ? "fmt--floating" : ""}" role="toolbar" aria-label="Add formatting">${kinds.map((kind, i) =>
		`<span class="fmt-item">${i > 0 && INLINE.includes(kind) !== INLINE.includes(kinds[i - 1]) ? `<span class="fmt-sep"></span>` : ""}<button type="button" ${id && `id="${id}-format-${kind}"`} class="fmt-b" aria-pressed="${active === kind}">${svg(16, sized(16), stroke(1.4), FORMATS[kind])}${kind[0].toUpperCase() + kind.slice(1)}</button></span>`).join("")}</div>`;
const floatOver = (id, width, height) => shown(id, width, fmt(DOC, { active: "heading", floating: true }), `position: relative; height: ${height}px`);
const boxed = (id, width, { value = "", record = "Record", on = false, off = false, send = false, problem = "", bare = "" } = {}) => {
	const recording = record
		? `<button type="button" id="${id}-rec" class="btn composer-record" aria-pressed="${on}" ${off ? "disabled" : ""}>${record}</button>`
		: "";
	const composer = `<div class="composer"><div class="composer-col"><div class="composer-box"><textarea id="${id}-field" rows="1" placeholder="Reply to Ada…" aria-label="Reply">${value}</textarea><div class="composer-row">${fmt(CHAT, { id })}${recording}<button type="button" id="${id}-send" class="btn btn--accent" ${send ? "" : "disabled"}>Send</button></div></div>${problem && `<p class="composer-problem">${problem}</p>`}</div></div>`;
	return shown(id, width, bare ? `<div class="${bare}">${composer}</div>` : composer);
};
const pageParts = () => {
	const lines = Array.from({ length: 9 }, (_, i) => `Line ${i + 1}`).join("\n");
	const ready = { send: true };
	return `<div class="g-col" style="gap: var(--sp-4)">${[
		shown("p-head", 700, head(`${chipq("Person")}<span class="doc-state">${PAGE_WHAT}</span>`)),
		shown("p-head-long", 420, head(`${chipq("Task")}<h2>A title that is far too long for the header of a narrow pane</h2><span class="meta">and a few words after it that are cut as well</span>`)),
		shown("p-titles", 640, h1("Pricing page") + h1(`<span class="avatar avatar--human">AL</span>Ada Lovelace`, "who-title") + stood("Working on two things.") + h3("Waiting for you", "3") + none("Nothing waits here.")),
		shown("p-titles-narrow", 300, h1("A page title that goes on to more lines than one") + h1(PAGE_WORD) + stood("A long sentence of where it stands, which goes on to a second line.") + h3("Instructions, skills and memory", "12 of them")),
		shown("p-crumbs", 560, crumbs("Where you are", [["p-crumb-a", "Product"], ["p-crumb-b", "You"]], "Claude for Ada")),
		shown("p-crumbs-narrow", 260, crumbs("Where you are in this task", [["p-crumb-c", "The whole task"], ["p-crumb-d", "A part with a long name that wraps onto lines"]], "Write the launch note for Monday")),
		framed("p-page", 900, 520),
		framed("p-page-narrow", 640, 640),
		shown("p-doc", 900, `<article class="page">${h1("Pricing page")}<p style="font: var(--t-body)">A document's column leaves room at its right for the comments on it.</p></article>`),
		shown("p-tbox", 272, infoBox()),
		whoRows("p-who", 640),
		whoRows("p-who-narrow", 340),
		shown("p-fmt-chat", 560, fmt(CHAT, { id: "p-fmt-chat" })),
		shown("p-fmt-pressed", 560, fmt(CHAT, { active: "bold" })),
		shown("p-fmt-doc", 900, fmt(DOC)),
		shown("p-fmt-narrow", 300, fmt(CHAT)),
		floatOver("p-float", 900, 120),
		floatOver("p-float-narrow", 360, 200),
		boxed("p-box", 700),
		boxed("p-box-filled", 700, { value: "@Ada can you look at this?", ...ready }),
		boxed("p-box-tall", 700, { value: lines, ...ready }),
		boxed("p-box-narrow", 360, { value: `${PAGE_WORD} then ordinary words that go on to a second line of the box.`, ...ready }),
		boxed("p-box-record", 700, { record: "Stop", on: true }),
		boxed("p-box-stopping", 700, { record: "Stop", on: true, off: true }),
		boxed("p-box-call", 700, { off: true }),
		boxed("p-box-problem", 700, { problem: "The microphone is off for HyperIdle." }),
		boxed("p-box-bare", 640, { record: "", bare: "task-reply" }),
	].join("")}</div>`;
};
sections.push(["Page", pageParts]);

// design/gallery_nav.rs: the sidebar, in the classes of Sidebar.tsx.
const side = (id, inner, css = "") => `<div id="${id}" style="display: flex; flex-direction: column; width: 347px; background: var(--sunk); ${css}">${inner}</div>`;
const desktop = (inner) => `<div data-shell="desktop" style="display: contents">${inner}</div>`;
const BELL = `<svg viewBox="0 0 16 16" aria-hidden="true"><path d="M4 11V7a4 4 0 0 1 8 0v4l1 1.5H3zM6.5 14h3" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" stroke-linecap="round"/></svg>`;
const navTop = (id, unread, open) =>
	`<div class="nav-top"><div class="nav-find"><button type="button" id="${id}-find" class="find-btn"><span>Find or ask…</span><kbd>⌘K</kbd></button><button type="button" id="${id}-bell" class="bell" aria-label="Notifications, ${unread} new" aria-expanded="${open}">${BELL}${unread > 0 ? `<span class="bell-n">${unread}</span>` : ""}</button></div></div>`;
const spineList = (prefix) =>
	`<div class="spines nav-spines">${[["a", "Conversations", 2, true], ["b", "Work", 0, false], ["c", "Knowledge", 12, false]].map(([k, words, n, on]) =>
		`<button type="button" id="${prefix}-${k}" class="spine" aria-current="${on}"><span>${words}</span>${n > 0 ? `<span class="spine-count spine-count--flag">${n}</span>` : ""}</button>`).join("")}</div>`;
const sepLine = `<hr class="nav-sep">`;
const modeSwitch = (prefix, label, a, b) =>
	`<fieldset class="nav-mode" aria-label="${label}"><button type="button" id="${prefix}-mode-a" class="nav-mode-btn" aria-pressed="true">${a}</button><button type="button" id="${prefix}-mode-b" class="nav-mode-btn" aria-pressed="false">${b}</button></fieldset>`;
const navAdd = (id, on) => `<button type="button" id="${id}" class="nav-add" aria-current="${on}"><span aria-hidden="true">+</span>New conversation</button>`;
const convBar = (prefix, on) => `<div class="nav-bar">${navAdd(`${prefix}-add`, on)}${modeSwitch(prefix, "Conversations view", "Inbox", "My order")}</div>`;
const workBar = (prefix, team, open, link, menu = "") =>
	`<div class="nav-bar nav-bar--work"><div class="team-pick"><button type="button" id="${prefix}-team" class="team-btn" aria-expanded="${open}">${team}<svg viewBox="0 0 12 12" aria-hidden="true"><path d="M3 4.5l3 3 3-3" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"/></svg></button>${link === null ? "" : `<button type="button" id="${prefix}-link" class="team-link" aria-current="${link}">The team ›</button>`}${menu}</div>${modeSwitch(prefix, "Work view", "Inbox", "My order")}</div>`;
const workMenu = `<div class="team-menu" role="menu" aria-label="Work of one team">${[["All teams", "12 tasks", true], ["Design", "1 task", false], ["Product", "4 tasks", false]].map((t, i) => teamRow(`v-menu-${i}`, ...t)).join("")}</div>`;
const item = (title, state, mark, who, age, extra = {}) => ({ title, state, mark, who, age, ...extra });
const ARCHIVE = `<svg class="nrow-act-ic" viewBox="0 0 14 14" aria-hidden="true"><path d="M2 3h10v2.2H2zM3 5.2v6.3h8V5.2M5.5 7.8h3" fill="none" stroke="currentColor" stroke-width="1.15" stroke-linecap="round" stroke-linejoin="round"/></svg>`;
const GLYPHS_ = { queued: "○", run: "◐", done: "✓", stopped: "■" };
const rowMark = ({ mark, state }) => {
	if (!mark) return "";
	const inside = mark === "input" || mark === "review" ? `<span class="need" title="${state}"><svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round">${needSvg[mark]}</svg></span>` : mark === "mention" ? "@" : GLYPHS_[mark];
	return `<span class="nrow-mark${mark === "mention" ? " nrow-mark--mention" : ""}" role="img" aria-label="${state}" title="${state}">${inside}</span>`;
};
const rowOf = (key, it, { current = false, muted = false, act = "", drag = "" } = {}) =>
	`<div class="nrow-wrap${drag === "over" ? " nrow-wrap--over" : drag === "can" ? " nrow-wrap--drag" : ""}"><button type="button" id="${key}-row" class="nrow${muted ? " nrow--done" : ""}" aria-current="${current}"><span class="nrow-top"><span class="nrow-title${it.yours || it.fresh ? " nrow-title--strong" : ""}">${it.title}</span><span class="nrow-age">${it.age}</span></span>${rowMark(it)}<span class="nrow-sub">${it.mark ? "" : `<span class="nrow-state${it.fresh ? " nrow-state--fresh" : ""}">${it.state}</span>`}<span class="nrow-who">${it.who}</span></span></button>${act ? `<button type="button" id="${key}-act" class="nrow-act" aria-label="${act === "archive" ? "Archive" : "Mark seen"}" title="${act === "archive" ? "Archive" : "Mark seen"}">${act === "archive" ? ARCHIVE : "✓"}</button>` : ""}</div>`;
const doneItem = item("Choose the colours", "Done", "done", "Ada", "3 Sept");
const replyItem = item("Onboarding copy", "New reply", null, "Claude for Ada", "12m", { fresh: true });
const plainItem = item("Release notes", "You:", null, "Looks good to me", "Mon");
const ROWS = [
	["v-r-input", item("Which plan should the bill use?", "Needs input", "input", "Claude for Ada asks", "2m", { yours: true })],
	["v-r-review", item("First bill page", "Needs review", "review", "Finn", "8h", { yours: true })],
	["v-r-mention", item("Plan names", "Mentioned you", "mention", "Ada", "now", { yours: true })],
	["v-r-queued", item("Write the launch note", "Queued", "queued", "Ada", "1h")],
	["v-r-run", item("Draft the pricing page", "3 of 5 done", "run", "Claude for Ada", "4m")],
	["v-r-done", doneItem],
	["v-r-stopped", item("Old landing page", "Stopped", "stopped", "", "2 Jan")],
	["v-r-new", replyItem],
	["v-r-plain", plainItem],
	["v-r-long", item("A title that is far too long to fit beside its age in the sidebar at this width", "Claude for Ada:", null, "and a preview of the last message that is long as well and is cut", "yesterday")],
	["v-r-bare", item("Nothing said yet", "", null, "", "now")],
	["v-r-current", plainItem, { current: true }],
	["v-r-muted", doneItem, { muted: true }],
	["v-r-muted-new", replyItem, { muted: true }],
	["v-r-archive", plainItem, { act: "archive" }],
	["v-r-seen", replyItem, { act: "seen" }],
	["v-r-current-act", plainItem, { current: true, act: "archive" }],
	["v-r-drag", plainItem, { drag: "can" }],
	["v-r-over", plainItem, { drag: "over" }],
	["v-r-over-current", plainItem, { drag: "over", current: true }],
];
const foldBtn = (id, words, n, open) => `<button type="button" id="${id}" class="nav-fold" aria-expanded="${open}"><span class="chev" aria-hidden="true">›</span><span>${words}</span><span class="nav-fold-n">${n}</span></button>`;
const DOC_IC = `<svg class="doc-ic" viewBox="0 0 14 14" aria-hidden="true"><path d="M3 1.5h5l3 3v8H3z M8 1.5v3h3" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linejoin="round"/></svg>`;
const TEAM_IC = `<svg class="doc-ic" viewBox="0 0 14 14" aria-hidden="true"><path d="M5 6.2a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM1.5 12c0-2 1.6-3.5 3.5-3.5S8.5 10 8.5 12M9.6 6.4a1.7 1.7 0 1 0 0-3.4M10.4 8.6c1.3.3 2.1 1.6 2.1 3.4" fill="none" stroke="currentColor" stroke-width="1.1" stroke-linecap="round"/></svg>`;
const docRow = (id, title, { space = false, kids = 0, open = false, current = false, icon = "", note = "" } = {}) => {
	const parent = space || kids > 0;
	return `<div class="tree-row${space ? " tree-row--space" : ""}" aria-current="${current}">${parent ? `<button type="button" id="tree-${id}-fold" class="tree-fold" aria-expanded="${open}" aria-label="${open ? "Fold" : "Unfold"}"><span class="chev">›</span></button>` : `<span class="tree-fold"></span>`}${space ? `<span class="tree-icon">${TEAM_IC}</span>` : `<button type="button" id="tree-${id}-icon" class="tree-icon" aria-label="Change icon">${icon ? `<span class="emoji">${icon}</span>` : DOC_IC}</button>`}<button type="button" id="tree-${id}-title" class="tree-title"><span class="tree-name">${title}</span></button>${note ? `<span class="tree-note">${note}</span>` : ""}${space ? `<span class="tree-note">space</span>` : ""}${parent && !open ? `<span class="tree-count">${kids}</span>` : ""}<button type="button" id="tree-${id}-add" class="tree-add" aria-label="New document in ${title}" title="New document in ${title}">+</button></div>`;
};
const kids = (inner) => `<div class="tree-kids">${inner}</div>`;
const treeOf = () =>
	`<section class="tree-wrap" aria-label="All documents"><div class="tree">${[
		docRow("sp", "Design", { space: true, kids: 1, open: true }),
		kids([
			docRow("plans", "Plan names", { icon: "📦", current: true }),
			docRow("draft", "Pricing calculator", { note: "app · draft" }),
			docRow("folded", "Handbook", { kids: 2 }),
			docRow("open", "Launch", { kids: 1, open: true, note: "draft" }),
			kids(docRow("note", "Launch note")),
			docRow("long", "A document with a very long title that has to be cut"),
		].join("")),
		docRow("sp2", "Product", { space: true }),
	].join("")}</div></section>`;
const ICONS = ["", "📦", "💷", "⏳", "📊", "✨", "🛠️", "🚀", "🧭", "💬", "📌", "🧪", "📣", "🔒", "🎯", "📚"];
const iconPick = `<div class="icon-pick" role="dialog" aria-label="Pick an icon">${ICONS.map((c, i) => `<button type="button" id="v-icon-${i}" aria-pressed="${c === "📦"}">${c ? `<span class="emoji">${c}</span>` : DOC_IC}</button>`).join("")}</div>`;
const noteOf = (id, title, age, what, unread) =>
	`<button type="button" id="${id}" class="note"><span class="nrow-top"><span class="nrow-title${unread ? " nrow-title--strong" : ""}">${title}</span><span class="nrow-age">${age}</span></span><span class="note-what${unread ? " note-what--new" : ""}">${what}</span></button>`;
const bellNotes = (empty) => {
	const s = empty ? "-empty" : "";
	const foot = `<footer class="notes-f"><span>You get these for what you follow.</span><button type="button" id="v-change${s}" class="notes-act">Change what you are told about</button></footer>`;
	return `<div class="notes" role="dialog" aria-label="Notifications"><header class="notes-h"><span>Notifications</span><button type="button" id="v-mark-all${s}" class="notes-act">Mark all read</button><button type="button" id="v-notes-x${s}" class="notes-x" aria-label="Close">✕</button></header>${empty
		? `<p class="nav-empty">Nothing yet. What happens in what you follow shows up here.</p>`
		: noteOf("v-note-new", "Draft the pricing page", "2m", "New reply · Claude for Ada", true) + noteOf("v-note-old", "A title that is far too long to fit beside its age in the notifications list", "yesterday", "Task done · Ada", false)}${foot}</div>`;
};
const notesBox = (id, height, empty) => `<div id="${id}" style="position: relative; width: 640px; height: ${height}px; background: var(--canvas)">${anchor(0, 0, 240, height, bellNotes(empty))}</div>`;
const navYou = (id, waiting, on) => `<button type="button" id="${id}" class="nav-you" aria-current="${on}" title="Your page: what waits for you, and your settings"><span class="avatar avatar--human">AL</span><span class="nav-you-name">You</span><span class="nav-you-sub">${waiting} waiting for you</span></button>`;
const navColumn = () => desktop(`<nav id="v-nav" class="nav nav--rel" aria-label="Sidebar" style="width: 348px; height: 700px">${navTop("v-nav", 3, false)}${spineList("v-nav-spine")}${sepLine}<div class="nav-list">${convBar("v-nav", false)}${ROWS.slice(0, 12).map(([key, it, o]) => rowOf(key.replace("v-r-", "vn-"), it, o)).join("")}</div>${navYou("v-nav-you", 3, false)}</nav>`);
const sidebar = () => `<div class="g-col" style="gap: var(--sp-4)">${[
	navColumn(),
	side("v-top", navTop("v-top", 3, false)),
	desktop(side("v-top-desktop", navTop("v-top-desktop", 12, true))),
	side("v-top-quiet", navTop("v-top-quiet", 0, false)),
	side("v-spines", spineList("v-spine")),
	side("v-sep", sepLine + `<div style="height: var(--sp-1)"></div>`),
	side("v-bar", convBar("v-bar", false)),
	side("v-bar-new", convBar("v-barn", true)),
	side("v-bar-work", workBar("v-bw", "Design", false, false)),
	side("v-bar-all", workBar("v-ba", "All teams", true, null)),
	side("v-bar-on", workBar("v-bo", "Product", false, true)),
	side("v-bar-end", `<div class="nav-bar nav-bar--end">${modeSwitch("v-be", "Knowledge view", "Inbox", "Tree")}</div>`),
	side("v-menu", workBar("v-mo", "All teams", true, null, workMenu) + `<div style="height: 150px"></div>`),
	side("v-new", `<p class="nav-new">3 new since you started · it waits here</p><div style="height: var(--sp-1)"></div>`),
	side("v-empty", `<p class="nav-empty">No tasks here yet. Hand something to an agent in a conversation and it shows up here.</p>`),
	side("v-subhead", `<p class="nav-subhead">Pinned</p><hr class="nav-subsep"><p class="nav-subhead">Pinned</p>`),
	...ROWS.map(([key, it, o]) => side(key, rowOf(key, it, o))),
	side("v-fold-closed", `<div class="nav-fold-wrap">${foldBtn("v-fold", "Archived", 23, false)}</div>`),
	side("v-fold-open", `<div class="nav-fold-wrap">${foldBtn("v-fold-o", "Library", 7, true)}<div class="nav-fold-body">${rowOf("v-f1", doneItem, { muted: true })}<button type="button" id="v-more" class="nav-more">Show more (3 left)</button></div></div>`),
	side("v-tree", treeOf()),
	side("v-icons", iconPick + `<div style="height: var(--sp-1)"></div>`),
	notesBox("v-notes", 340, false),
	notesBox("v-notes-empty", 230, true),
	side("v-you", navYou("v-you-btn", 3, false)),
	side("v-you-on", navYou("v-you-on-btn", 0, true)),
].join("")}</div>`;
sections.push(["Sidebar", sidebar]);

document.body.insertAdjacentHTML(
	"afterbegin",
	el("g-page", "", row("var(--sp-2)", looks) +
		sections.map(([title, content]) => el("g-section", "", el("g-title", "", title) + content())).join("")),
);

const mp = document.querySelector("#m-graph .mp");
const origin = mp.getBoundingClientRect();
const boxOf = (id) => {
	const r = document.getElementById(id).getBoundingClientRect();
	return [r.left - origin.left, r.top - origin.top, r.right - origin.left, r.bottom - origin.top];
};
const [price, built, check] = ["g-price", "g-page", "g-check"].map(boxOf);
for (const [d, cls] of [
	[`M${price[0] + 23} ${price[3] + 2}V${built[1] - 4}`, "wait"],
	[`M${built[2] + 3} ${built[1] + 20}C${built[2] + 40} ${built[1] + 20} ${check[0] - 40} ${check[1] + 20} ${check[0] - 7} ${check[1] + 20}`, "wait wait--open"],
]) {
	const line = document.createElementNS("http://www.w3.org/2000/svg", "path");
	for (const [name, value] of Object.entries({ d, class: cls, "marker-end": "url(#wait-end)" })) line.setAttribute(name, value);
	mp.querySelector("svg").append(line);
}
