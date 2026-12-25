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

document.body.insertAdjacentHTML(
	"afterbegin",
	el("g-page", "", row("var(--sp-2)", looks) +
		sections.map(([title, content]) => el("g-section", "", el("g-title", "", title) + content())).join("")),
);
