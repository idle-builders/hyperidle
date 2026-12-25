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

// ?look=Dark: the choice the native buttons make.
const chosen = new URLSearchParams(location.search).get("look") ?? "Like this computer";
const dark = chosen === "Dark" || (chosen === "Like this computer" && matchMedia("(prefers-color-scheme: dark)").matches);
document.documentElement.dataset.mode = dark ? "dark" : "light";

const looks = ["Light", "Dark", "Like this computer"]
	.map((look) => el("g-look", `aria-pressed="${look === chosen}"`, look))
	.join("");
document.body.insertAdjacentHTML(
	"afterbegin",
	el("g-page", "", row("var(--sp-2)", looks) +
		sections.map(([title, content]) => el("g-section", "", el("g-title", "", title) + content())).join("")),
);
