import { PGlite } from "@electric-sql/pglite";

const dbPath = "/private/tmp/claude-501/-Users-tg-hyperidle/688772ce-9a52-4a8a-b1c6-333cd8c17a32/scratchpad/collab-run/pg";
const db = new PGlite(dbPath);
await db.waitReady;

const tables = await db.query(`
  SELECT table_name FROM information_schema.tables 
  WHERE table_schema = 'public' ORDER BY table_name
`);
console.log("Tables:", JSON.stringify((tables.rows as any[]).map((r: any) => r.table_name)));
await db.close();
