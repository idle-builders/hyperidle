import { addSpaceFolder, ensureAgentSpace } from "@hyperidle/run-orchestration";
import { applyRunnerMigrations, createPgliteRunnerDb } from "@hyperidle/runner-db";
import path from "node:path";
import { fileURLToPath } from "node:url";

const S = process.env.S!;
const CLAUDE_AGENT_ID = process.env.CLAUDE_ID!;
const CODEX_AGENT_ID = process.env.CODEX_ID!;
const REPO_PATH = path.join(S, "repo");
const DATA_DIR = path.join(S, "runner");
const SPACES_DIR = path.join(S, "spaces");

process.env.HYPERIDLE_SPACES_DIR = SPACES_DIR;

const Dirname = path.dirname(fileURLToPath(import.meta.url));
const migrationsFolder = path.resolve(Dirname, "framework", "runner-db", "drizzle");

await applyRunnerMigrations(DATA_DIR, migrationsFolder);
const handle = await createPgliteRunnerDb(DATA_DIR);
const db = handle.db;

const claudeSpace = await ensureAgentSpace(db, CLAUDE_AGENT_ID, "claude", undefined, SPACES_DIR);
console.log("Claude space:", claudeSpace);
const addResult = addSpaceFolder(claudeSpace, REPO_PATH, "repo");
console.log("Add folder result:", JSON.stringify(addResult));

const codexSpace = await ensureAgentSpace(db, CODEX_AGENT_ID, "codex", undefined, SPACES_DIR);
console.log("Codex space:", codexSpace);

await handle.close();
console.log("Done");
