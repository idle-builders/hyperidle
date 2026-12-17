/**
 * Full collab scenario setup:
 * 1. Rotate keys for both agents (edit_user key: "new")
 * 2. Seed runner DB (at runner-pg/) with those keys + Claude's space path
 * 3. Set up Claude's space folder symlink -> scratch repo
 *
 * Usage:
 *   S=... PERSON_KEY=... CLAUDE_ID=... CODEX_ID=... tsx collab-setup.mts
 */
import { addSpaceFolder, ensureAgentSpace, persistAgentRunnerKey } from "@hyperidle/run-orchestration";
import { applyRunnerMigrations, createPgliteRunnerDb } from "@hyperidle/runner-db";
import path from "node:path";
import { fileURLToPath } from "node:url";

const S = process.env["S"]!;
const PERSON_KEY = process.env["PERSON_KEY"]!;
const SERVER_URL = process.env["SERVER_URL"] ?? "http://127.0.0.1:3191";
const CLAUDE_ID = process.env["CLAUDE_ID"]!;
const CODEX_ID = process.env["CODEX_ID"]!;
const REPO_PATH = path.join(S, "repo");
// Runner DB path must match what startRunner uses: dataDir/runner-pg
const RUNNER_DATA_DIR = path.join(S, "runner");
const RUNNER_DB_DIR = path.join(RUNNER_DATA_DIR, "runner-pg");
const SPACES_DIR = path.join(S, "spaces");

process.env["HYPERIDLE_SPACES_DIR"] = SPACES_DIR;

const Dirname = path.dirname(fileURLToPath(import.meta.url));
const migrationsFolder = path.resolve(Dirname, "framework", "runner-db", "drizzle");

console.log("Initializing runner DB at", RUNNER_DB_DIR);
await applyRunnerMigrations(RUNNER_DB_DIR, migrationsFolder);
const handle = await createPgliteRunnerDb(RUNNER_DB_DIR);
const db = handle.db;

// Rotate Claude agent key
console.log("Rotating Claude agent key...");
const claudeResult = await fetch(`${SERVER_URL}/api/actions/edit_user`, {
  method: "POST",
  headers: { "X-API-Key": PERSON_KEY, "Content-Type": "application/json" },
  body: JSON.stringify({ id: CLAUDE_ID, key: "new" }),
});
const claudeData = (await claudeResult.json()) as { ok: boolean; data?: { key?: string } };
if (!claudeData.ok || !claudeData.data?.key) {
  console.error("Failed to rotate Claude key:", JSON.stringify(claudeData));
  process.exit(1);
}
const claudeKey = claudeData.data.key;
console.log("Claude key rotated:", claudeKey.slice(0, 8) + "...");

// Rotate Codex agent key
console.log("Rotating Codex agent key...");
const codexResult = await fetch(`${SERVER_URL}/api/actions/edit_user`, {
  method: "POST",
  headers: { "X-API-Key": PERSON_KEY, "Content-Type": "application/json" },
  body: JSON.stringify({ id: CODEX_ID, key: "new" }),
});
const codexData = (await codexResult.json()) as { ok: boolean; data?: { key?: string } };
if (!codexData.ok || !codexData.data?.key) {
  console.error("Failed to rotate Codex key:", JSON.stringify(codexData));
  process.exit(1);
}
const codexKey = codexData.data.key;
console.log("Codex key rotated:", codexKey.slice(0, 8) + "...");

// Persist keys to runner DB so the runner loads them on startup
await persistAgentRunnerKey(db, CLAUDE_ID, claudeKey);
await persistAgentRunnerKey(db, CODEX_ID, codexKey);
console.log("Keys persisted to runner DB");

// Set up Claude's space in runner DB pointing to the scratch spaces dir
const claudeSpacePath = await ensureAgentSpace(db, CLAUDE_ID, "claude", undefined, SPACES_DIR);
console.log("Claude space path:", claudeSpacePath);

// Add repo folder symlink to Claude's space
const addResult = addSpaceFolder(claudeSpacePath, REPO_PATH, "repo");
console.log("Add repo folder result:", JSON.stringify(addResult));

// Set up Codex's space
const codexSpacePath = await ensureAgentSpace(db, CODEX_ID, "codex", undefined, SPACES_DIR);
console.log("Codex space path:", codexSpacePath);

await handle.close();
console.log("Setup complete.");
console.log("CLAUDE_KEY=" + claudeKey);
console.log("CODEX_KEY=" + codexKey);
