// Pictures the old gallery, light and dark.
// node tools/parity/gallery/shoot.mjs <old app> <folder>
import { open } from "./old.mjs";

const { browser, page } = await open(process.argv[2], { width: 1200, height: 900 });
for (const scheme of ["light", "dark"]) {
	await page.emulateMedia({ colorScheme: scheme });
	await page.goto("http://parity/gallery.html", { waitUntil: "networkidle" });
	await page.evaluate(() => document.fonts.ready);
	await page.screenshot({ path: `${process.argv[3]}/old-${scheme}.png`, fullPage: true });
}
await browser.close();
