import { chromium } from "playwright";
import path from "node:path";
import fs from "node:fs";

const S = process.env.S!;
const shotsDir = path.join(S, "shots");
fs.mkdirSync(shotsDir, { recursive: true });

const browser = await chromium.launch({ headless: true });
const context = await browser.newContext({ deviceScaleFactor: 2 });
const page = await context.newPage();

// Navigate to the HyperIdle app (web running at 5173, server at 3191)
// Try web UI first
let webPort = 5173;
await page.goto(`http://localhost:${webPort}/`);
await page.waitForLoadState("networkidle", { timeout: 5000 }).catch(() => {});
await page.screenshot({ path: path.join(shotsDir, "01-app.png") });
console.log("Shot 1: app at", page.url());

// Try to find a tasks/thread view
// Set auth in localStorage
await page.evaluate((key) => { localStorage.setItem("devKey", key); }, "collab-test-key");
await page.reload();
await page.waitForLoadState("networkidle", { timeout: 5000 }).catch(() => {});
await page.screenshot({ path: path.join(shotsDir, "02-authed.png") });
console.log("Shot 2: after auth attempt");

await browser.close();
console.log("Done. Shots in:", shotsDir);
