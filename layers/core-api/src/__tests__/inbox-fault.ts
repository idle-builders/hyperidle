import type { HyperIdleDb } from "@hyperidle/db";
import { type SQL, sql } from "drizzle-orm";

/** Use a real failed insert so the DB, not a stub, decides what rolls back. */
export async function withInboxFault(
	db: HyperIdleDb,
	when: SQL,
	check: () => Promise<void>,
): Promise<void> {
	await db.execute(sql`CREATE FUNCTION reject_wake() RETURNS trigger AS $$
 BEGIN RAISE EXCEPTION 'test inbox unavailable'; END; $$ LANGUAGE plpgsql`);
	try {
		await db.execute(sql`CREATE TRIGGER reject_wake BEFORE INSERT ON inbox
 FOR EACH ROW WHEN (${when}) EXECUTE FUNCTION reject_wake()`);
		await check();
	} finally {
		await db.execute(sql`DROP FUNCTION reject_wake() CASCADE`);
	}
}
