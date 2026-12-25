// Writes what the browser computes for every token of the old tokens.css, light and dark.
// node tools/parity/gallery/tokens.mjs <old app> > applications/native/src/design/tokens.tsv
import { open } from "./old.mjs";

const { browser, page } = await open(process.argv[2], { width: 800, height: 600 });
await page.goto("http://parity/gallery.html");

const read = (mode) =>
	page.evaluate((mode) => {
		document.documentElement.dataset.mode = mode;
		const names = new Set();
		const walk = (rules) => {
			for (const rule of rules) {
				for (const name of rule.style ?? []) if (name.startsWith("--")) names.add(name);
				if (rule.cssRules) walk(rule.cssRules);
			}
		};
		walk([...document.styleSheets].find((s) => s.href.endsWith("tokens.css")).cssRules);
		const probe = document.body.appendChild(document.createElement("div"));
		const computed = (property, name) => {
			probe.style.cssText = "";
			probe.style[property] = `var(${name})`;
			return getComputedStyle(probe)[property];
		};
		const number = (x) => String(Number(Number(x).toFixed(3)));
		const colour = (css) => {
			const n = css.match(/[\d.]+/g).map(Number);
			const scale = css.startsWith("color(") ? 255 : 1;
			const [r, g, b] = n.slice(0, 3).map((c) => Math.round(c * scale));
			return `${r} ${g} ${b} ${number(n[3] ?? 1)}`;
		};
		const value = (name) => {
			const raw = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
			if (name.startsWith("--t-")) {
				probe.style.cssText = `font: var(${name})`;
				const s = getComputedStyle(probe);
				const family = s.fontFamily.split(",")[0].replaceAll('"', "");
				return `${s.fontSize} ${s.fontWeight} ${number(parseFloat(s.lineHeight))}px ${family}`;
			}
			if (name.startsWith("--sh-"))
				return computed("boxShadow", name)
					.split(/,(?![^(]*\))/)
					.map((layer) => {
						const [, paint, rest] = layer.trim().match(/^(\S+\(.*?\)) (.*)$/);
						return `${rest.replaceAll("px", "")} ${colour(paint)}`;
					})
					.join("; ");
			if (name.startsWith("--font-")) return computed("fontFamily", name);
			if (name.startsWith("--dur-")) return computed("transitionDuration", name);
			if (name === "--ease") return computed("transitionTimingFunction", name);
			if (name === "--glass-blur") return computed("backdropFilter", name);
			if (name === "--w-measure") return raw;
			if (/^--(sp-|r$|r-|w-|line-w)/.test(name)) return computed("width", name);
			return colour(computed("color", name));
		};
		const out = Object.fromEntries([...names].sort().map((n) => [n.slice(2), value(n)]));
		probe.remove();
		return out;
	}, mode);

// How wide the fonts set one line, per weight: 550 and 600 have no file of their own.
const widths = await page.evaluate(async () => {
	const faces = [400, 500, 550, 600, 700].map((w) => [`${w}`, `${w} 15px "Space Grotesk"`]);
	faces.push(["mono", `400 13px "Space Mono"`]);
	const out = [];
	for (const [name, font] of faces) {
		await document.fonts.load(font);
		const line = document.body.appendChild(document.createElement("span"));
		line.style.cssText = `font: ${font}; white-space: nowrap`;
		line.textContent = "Sphinx of black quartz, judge my vow 0123456789";
		out.push([name, String(line.getBoundingClientRect().width)]);
		line.remove();
	}
	return out;
});

const light = await read("light");
const dark = await read("dark");
const cdp = await page.context().newCDPSession(page);
await cdp.send("Emulation.setEmulatedMedia", {
	features: [{ name: "prefers-reduced-transparency", value: "reduce" }],
});
const solid = [await read("light"), await read("dark")];
await browser.close();

for (const name of Object.keys(light)) console.log([name, light[name], dark[name]].join("\t"));
for (const name of Object.keys(light))
	if (solid[0][name] !== light[name] || solid[1][name] !== dark[name])
		console.log([`${name}@solid`, solid[0][name], solid[1][name]].join("\t"));
for (const [name, width] of widths) console.log([`width@${name}`, width, width].join("\t"));
