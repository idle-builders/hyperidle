// Seeds the old app's demo company and writes it to crates/parity/world.json.
//   <old checkout>/node_modules/.bin/tsx tools/parity/world.mjs <old checkout>
import * as fs from "node:fs";
import * as path from "node:path";
import { pathToFileURL } from "node:url";
import { temporaryFolder, runWatched } from "./programs.mjs";

if (!process.argv[2]) throw new Error("Expected the old checkout");
const old = path.resolve(process.argv[2]);
const load = (file) => import(pathToFileURL(path.join(old, file)).href);
const temp = fs.realpathSync(temporaryFolder("/tmp/hiw."));
const data = path.join(temp, "hyperidle-pg");
// The same plain demo constants as crates/parity/src/lib.rs.
const keys = {
	finn: "parity-finn-key",
	maya: "parity-maya-key",
	builder: "parity-builder-key",
};

try {
	const secrets = path.join(temp, "secrets.json");
	fs.writeFileSync(secrets, JSON.stringify({ apiKey: keys.finn }));
	runWatched("npm", ["run", "setup", "--", "--demo", "--db-path", data, "--secrets", secrets], {
		cwd: old,
		stdio: "inherit",
		env: { ...process.env, PATH: `${path.dirname(process.execPath)}:${process.env.PATH}` },
	});

	const { createPgliteDb } = await load("framework/db/src/index.ts");
	const { createPgliteRunnerDb } = await load("framework/runner-db/src/index.ts");
	const { giveUserKey } = await load("layers/core-api/user/src/user-key.ts");
	const core = await createPgliteDb(data);
	await giveUserKey(core.db, "demo-human-maya", keys.maya);
	await giveUserKey(core.db, "demo-agent-builder", keys.builder);
	const runner = await createPgliteRunnerDb(path.join(temp, "runner-pg"));

	const dump = async (handle) => {
		const query = async (sql) => (await handle.db.execute(sql)).rows;
		const columns = await query(`SELECT table_name, column_name FROM information_schema.columns
			WHERE table_schema = 'public' AND is_generated = 'NEVER'
			ORDER BY table_name, ordinal_position`);
		const tables = {};
		for (const { table_name: table, column_name: column } of columns) {
			// The Rust schema has no email (migration 0135).
			if (table === "users" && column === "email") continue;
			(tables[table] ??= []).push(`"${column}"`);
		}
		const out = {};
		for (const [table, names] of Object.entries(tables)) {
			const rows = await query(
				`SELECT row_to_json(t) AS row FROM (SELECT ${names} FROM "${table}") t`,
			);
			if (rows.length) out[table] = rows.map((r) => r.row);
		}
		return out;
	};
	const workspace = await dump(core);
	const runnerRows = await dump(runner);
	await core.close();
	await runner.close();

	// The seeding moment, exact: the global team was made 100 days before it.
	const global = workspace.teams.find((t) => t.id === "demo-team-olsen-labs");
	const seededAt = new Date(Date.parse(global.created_at) + 100 * 86_400_000).toISOString();

	// The installed plugin names the folder it came from, inside the old checkout.
	const source = "tools/setup/src/demo-world/team-habits";
	fs.cpSync(path.join(old, source), path.join(temp, "demo-plugins/team-habits"), {
		recursive: true,
	});

	const files = {};
	const links = {};
	const walk = (dir) => {
		for (const entry of fs.readdirSync(path.join(temp, dir), { withFileTypes: true })) {
			const name = `${dir}/${entry.name}`;
			if (entry.name === ".git") continue;
			if (entry.isSymbolicLink())
				links[name.replace(/^demo-spaces/, "spaces")] = path.relative(
					temp,
					fs.realpathSync(path.join(temp, name)),
				);
			else if (entry.isDirectory()) walk(name);
			else files[name] = fs.readFileSync(path.join(temp, name), "utf-8");
		}
	};
	for (const dir of ["demo-folders", "demo-plugins", "demo-spaces", "installed-plugins"]) walk(dir);

	// One row to a line, with this computer's folders written as $ROOT.
	const lines = (entries) => `{\n${entries.join(",\n")}\n}`;
	const rows = (tables) =>
		lines(
			Object.entries(tables).map(
				([table, all]) =>
					`${JSON.stringify(table)}: [\n${all.map((r) => JSON.stringify(r)).join(",\n")}\n]`,
			),
		);
	const json = lines([
		`"seededAt": ${JSON.stringify(seededAt)}`,
		`"files": ${JSON.stringify(files, null, "\t")}`,
		`"links": ${JSON.stringify(links, null, "\t")}`,
		`"workspace": ${rows(workspace)}`,
		`"runner": ${rows(runnerRows)}`,
	])
		.replaceAll(`${temp}/demo-spaces`, "$ROOT/spaces")
		.replaceAll(temp, "$ROOT")
		.replaceAll(path.join(old, source), "$ROOT/demo-plugins/team-habits");
	JSON.parse(json);
	fs.writeFileSync(new URL("../../crates/parity/world.json", import.meta.url), `${json}\n`);
} finally {
	fs.rmSync(temp, { recursive: true, force: true });
}
// PGlite and the old packages keep handles open.
process.exit(0);
