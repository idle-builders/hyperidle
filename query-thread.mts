import { PGlite } from "@electric-sql/pglite";
const S = process.env.S!;
// Server DB
const pg = new PGlite(`${S}/server-data/data`);
const r = await pg.query(`
  SELECT id, sender_id, content, created_at 
  FROM messages 
  WHERE thread_id = 'c9becc1e-3acc-4a6c-94b9-c5e840a6e0e9'
  ORDER BY created_at
`);
console.log("Thread messages:", JSON.stringify((r.rows as any[]).map((m: any) => ({
  id: (m.id as string).slice(0,8),
  sender: (m.sender_id as string).slice(0,8),
  text: JSON.parse(m.content as string)?.text?.slice(0,120),
  at: m.created_at
}))));
await pg.close();
