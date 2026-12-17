import { chromium } from "playwright";
import path from "node:path";
import fs from "node:fs";

const S = process.env.S!;
const shotsDir = path.join(S, "shots");
fs.mkdirSync(shotsDir, { recursive: true });

const THREAD = "c9becc1e-3acc-4a6c-94b9-c5e840a6e0e9";
const TASK = "b2301cad-9653-48f8-af26-b75fa2c828b8";

const browser = await chromium.launch({ headless: true });
const context = await browser.newContext({ deviceScaleFactor: 2 });
const page = await context.newPage();

// Navigate to conversation thread
await page.goto(`http://localhost:5174/conversations/${THREAD}`);
await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
await page.waitForTimeout(2000);
await page.screenshot({ path: path.join(shotsDir, "03-thread.png"), fullPage: true });
console.log("Shot 3: thread", page.url());

// Navigate to task view
await page.goto(`http://localhost:5174/work/${TASK}`);
await page.waitForLoadState("networkidle", { timeout: 8000 }).catch(() => {});
await page.waitForTimeout(2000);
await page.screenshot({ path: path.join(shotsDir, "04-task.png"), fullPage: true });
console.log("Shot 4: task", page.url());

// Verify files exist
const tasksRepoDir = path.join(S, "spaces/claude-55cd58/tasks", TASK, "repo");
const notesTxt = fs.readFileSync(path.join(tasksRepoDir, "notes.txt"), "utf8");
const answerTxt = fs.readFileSync(path.join(tasksRepoDir, "answer.txt"), "utf8");
console.log("notes.txt:", JSON.stringify(notesTxt.trim()));
console.log("answer.txt:", JSON.stringify(answerTxt.trim()));

await browser.close();
