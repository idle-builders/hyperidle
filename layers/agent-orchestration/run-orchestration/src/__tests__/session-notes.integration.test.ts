import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { sessions } from "@hyperidle/runner-db";
import { eq } from "drizzle-orm";
import { expect, test } from "../__testing__/test-fixtures.js";
import { saveSessionNotesFile } from "../session-store.js";

const existing = "Existing notes";

test.for([
	{ files: { "task-notes.md": "Task notes only." }, saved: "Task notes only." },
	{
		files: { "session-notes.md": "Session wins.\n", "task-notes.md": "Ignored." },
		saved: "Session wins.\n",
	},
	{ files: { "session-notes.md": "  \n", "task-notes.md": "Ignored." }, saved: existing },
	{ files: {}, saved: existing },
])("saving sandbox notes from $files yields $saved", async ({ files, saved }, { runnerDb }) => {
	const sandbox = fs.mkdtempSync(path.join(os.tmpdir(), "session-notes-"));
	try {
		fs.mkdirSync(path.join(sandbox, "work"));
		for (const [name, body] of Object.entries(files)) {
			fs.writeFileSync(path.join(sandbox, "work", name), body);
		}
		await runnerDb.insert(sessions).values({
			id: "session-notes",
			agentId: "agent",
			modelTier: "standard",
			state: "active",
			startedAt: new Date().toISOString(),
			notes: existing,
		});

		await saveSessionNotesFile(runnerDb, "session-notes", sandbox);

		const [row] = await runnerDb.select().from(sessions).where(eq(sessions.id, "session-notes"));
		expect(row?.notes).toBe(saved);
	} finally {
		fs.rmSync(sandbox, { recursive: true, force: true });
	}
});
