import { PGlite } from "@electric-sql/pglite";
const S = process.env.S!;
const pg = new PGlite(`${S}/pg`);
// Find the messages table name
const tables = await pg.query(`SELECT table_name FROM information_schema.tables WHERE table_schema = 'public' ORDER BY table_name`);
console.log("Tables:", JSON.stringify((tables.rows as any[]).map((r: any) => r.table_name)));
await pg.close();
