#![cfg(unix)]
use hyperidle_storage::{
    Store,
    cluster::{Cluster, Mode},
    migrate,
};
use postgres::Client;
use std::{
    path::{Path, PathBuf},
    process::Command,
};
// Only this disposable fixture uses the previous runtime. Both stores are closed before export.
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const CATALOG: &str = r#"
SELECT table_name,
 jsonb_build_array(
  jsonb_agg(jsonb_build_array(column_name,udt_name,is_nullable,column_default,is_generated,generation_expression,is_identity) ORDER BY ordinal_position),
  (SELECT jsonb_agg(conname||' '||pg_get_constraintdef(oid) ORDER BY conname COLLATE "C") FROM pg_constraint WHERE conrelid=('public.'||quote_ident(table_name))::regclass),
  (SELECT jsonb_agg(indexdef ORDER BY indexname COLLATE "C") FROM pg_indexes WHERE schemaname='public' AND tablename=table_name),
  (SELECT jsonb_agg(jsonb_build_array(tgenabled,pg_get_triggerdef(oid)) ORDER BY tgname COLLATE "C") FROM pg_trigger WHERE NOT tgisinternal AND tgrelid=('public.'||quote_ident(table_name))::regclass)
 )::text AS shape,
 string_agg(quote_ident(column_name),',' ORDER BY ordinal_position) FILTER (WHERE is_generated='NEVER') AS cols
FROM information_schema.columns WHERE table_schema='public' GROUP BY table_name ORDER BY table_name"#;
const HISTORY: &str = "SELECT jsonb_agg(jsonb_build_array(created_at,hash) ORDER BY id)::text AS history FROM drizzle.__drizzle_migrations";
const EXPORT: &str = r#"
import {PGlite} from '@electric-sql/pglite';
import {writeFileSync,appendFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
const [dir,out,catalog,history]=process.argv.slice(1);
const pg=new PGlite(dir);
try{
if(dir.endsWith('runner-pg'))await pg.exec(`INSERT INTO pending_session_reports(session_id,agent_id,payload_json,created_at,next_retry_at) SELECT 'test','bot',json_build_object('n',n)::text,'2026','2026' FROM generate_series(1,3) n;DELETE FROM pending_session_reports WHERE session_id='test' AND payload_json::json->>'n'='3';`);
else await pg.exec(`INSERT INTO pending_workflow_events(change_id,step_id,retry_at) SELECT id,(SELECT min(id) FROM workflow_steps),timestamptz '2026-01-02 03:04:05.123456+00'-n*interval '1 day' FROM (SELECT id,row_number() OVER (ORDER BY id) n FROM changes ORDER BY id LIMIT 3) picked ORDER BY n;DELETE FROM pending_workflow_events WHERE sequence=3;`);
await pg.exec("BEGIN READ ONLY; SET LOCAL TIME ZONE 'UTC'");
writeFileSync(out+'/history',(await pg.query(history)).rows[0].history);
const tables=(await pg.query(catalog)).rows;
writeFileSync(out+'/schema',JSON.stringify(Object.fromEntries(tables.map(t=>[t.table_name,t.shape]))));
const manifest={};
for(const {table_name:t} of tables){
 if(!/^[a-z_][a-z0-9_]*$/.test(t))throw Error('unexpected table');
 const file=out+'/'+t+'.rows';
 writeFileSync(file,'');
 const hash=createHash('sha256');
 let count=0;
 await pg.exec('DECLARE batch CURSOR FOR SELECT to_jsonb(r)::text AS line FROM "'+t+'" r ORDER BY to_jsonb(r)::text COLLATE "C"');
 for(;;){
 const rows=(await pg.query('FETCH 8 FROM batch')).rows;
 if(!rows.length)break;
 for(const {line} of rows){appendFileSync(file,line+'\n');hash.update(line+'\n');count++}
 }
 await pg.exec('CLOSE batch');
 manifest[t]=[count,hash.digest('hex')];
}
writeFileSync(out+'/manifest',JSON.stringify(manifest));
const seq={};
for(const {sequencename:n} of (await pg.query("SELECT sequencename FROM pg_sequences WHERE schemaname='public'")).rows){
 if(!/^[a-z_][a-z0-9_]*$/.test(n))throw Error('unexpected sequence');
 seq[n]=(await pg.query('SELECT last_value::text,is_called FROM "'+n+'"')).rows[0];
}
writeFileSync(out+'/seq',JSON.stringify(seq));
await pg.exec('COMMIT');
}finally{await pg.close()}
"#;
fn export(root: &Path, dir: &Path, out: &Path) {
    fs::create_dir(out).unwrap();
    assert!(
        Command::new("node")
            .current_dir(root)
            .args(["--input-type=module", "-e", EXPORT])
            .arg(dir)
            .arg(out)
            .arg(CATALOG)
            .arg(HISTORY)
            .status()
            .unwrap()
            .success()
    );
}
// Row count and hash per table, taken from the source database.
type Manifest = BTreeMap<String, (usize, String)>;
fn verify(db: &mut impl postgres::GenericClient, expected: &Manifest) -> Result<()> {
    // to_jsonb prints timestamps in the session zone. The export used UTC.
    db.batch_execute("SET TIME ZONE 'UTC'")?;
    for (t, (count, hash)) in expected {
        let mut digest = Sha256::new();
        let mut n = 0;
        let mut rows = db.query_raw(
            &format!(
                r#"SELECT to_jsonb(r)::text FROM "{t}" r ORDER BY to_jsonb(r)::text COLLATE "C""#
            ),
            std::iter::empty::<&str>(),
        )?;
        use postgres::fallible_iterator::FallibleIterator;
        while let Some(row) = rows.next()? {
            digest.update(row.get::<_, &str>(0));
            digest.update(b"\n");
            n += 1;
        }
        if n != *count || format!("{:x}", digest.finalize()) != *hash {
            return Err(format!("row mismatch in {t}").into());
        }
    }
    Ok(())
}
fn import(out: &Path, db: &mut Client) -> Result<Manifest> {
    let mut tx = db.transaction()?;
    let schema: BTreeMap<String, String> = serde_json::from_slice(&fs::read(out.join("schema"))?)?;
    let mut tables = BTreeMap::new();
    for row in tx.query(CATALOG, &[])? {
        let t: String = row.get(0);
        if schema.get(&t) != Some(&row.get(1)) {
            return Err("schema mismatch".into());
        }
        tables.insert(t, row.get::<_, String>(2));
    }
    if schema.len() != tables.len() || tables.is_empty() {
        return Err("table count".into());
    }
    if tx.query_one(HISTORY, &[])?.get::<_, &str>(0) != fs::read_to_string(out.join("history"))? {
        return Err("history mismatch".into());
    }
    let manifest: Manifest = serde_json::from_slice(&fs::read(out.join("manifest"))?)?;
    if !manifest.keys().eq(tables.keys()) {
        return Err("manifest tables".into());
    }
    let edges=tx.query("SELECT a.relname::text,b.relname::text FROM pg_constraint c JOIN pg_class a ON a.oid=c.conrelid JOIN pg_class b ON b.oid=c.confrelid WHERE c.contype='f' AND a.oid<>b.oid",&[])?;
    let names = tables
        .keys()
        .map(|t| format!(r#""{t}""#))
        .collect::<Vec<_>>()
        .join(",");
    tx.batch_execute(&format!(
        "TRUNCATE {names};CREATE TEMP TABLE incoming(line text) ON COMMIT DROP"
    ))?;
    while !tables.is_empty() {
        let t = tables
            .keys()
            .find(|t| {
                !edges
                    .iter()
                    .any(|r| r.get::<_, &str>(0) == *t && tables.contains_key(r.get::<_, &str>(1)))
            })
            .ok_or("cyclic foreign keys")?
            .clone();
        let cols = tables.remove(&t).unwrap();
        let add = tx.prepare("INSERT INTO incoming VALUES($1)")?;
        for line in BufReader::new(fs::File::open(out.join(format!("{t}.rows")))?).lines() {
            tx.execute(&add, &[&line?])?;
        }
        tx.batch_execute(&format!(r#"INSERT INTO "{t}" ({cols}) OVERRIDING SYSTEM VALUE SELECT {cols} FROM (SELECT (jsonb_populate_record(NULL::"{t}",line::jsonb)).* FROM incoming) items; TRUNCATE incoming"#))?;
    }
    verify(&mut tx, &manifest)?;
    let seq: serde_json::Value = serde_json::from_slice(&fs::read(out.join("seq"))?)?;
    let names = tx.query(
        "SELECT sequencename FROM pg_sequences WHERE schemaname='public'",
        &[],
    )?;
    if seq.as_object().map(|s| s.len()) != Some(names.len()) {
        return Err("sequence count".into());
    }
    for row in names {
        let n: &str = row.get(0);
        let value: i64 = seq[n]["last_value"]
            .as_str()
            .ok_or("missing sequence")?
            .parse()?;
        let next = if seq[n]["is_called"].as_bool().ok_or("missing state")? {
            value.checked_add(1).ok_or("sequence exhausted")?
        } else {
            value
        };
        tx.batch_execute(&format!(r#"ALTER SEQUENCE "{n}" RESTART WITH {next}"#))?;
    }
    tx.commit()?;
    Ok(manifest)
}
#[test]
#[ignore = "needs legacy demo tooling and packaged PostgreSQL 18"]
fn transfer_closed_demo() {
    let bin = PathBuf::from(std::env::var_os("HI_POSTGRES_BIN").unwrap());
    let tmp = tempfile::tempdir().unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let profile = tmp.path().join("demo");
    std::fs::create_dir(&profile).unwrap();
    let workspace = profile.join("hyperidle-pg");
    assert!(
        Command::new(root.join("node_modules/.bin/tsx"))
            .current_dir(&root)
            .args([
                "tools/setup/src/setup-cli.ts",
                "--profile",
                "laptop",
                "--demo",
                "--db-path"
            ])
            .arg(&workspace)
            .env_remove("HYPERIDLE_API_KEY")
            .env("HOME", tmp.path())
            .status()
            .unwrap()
            .success()
    );
    let target = tmp.path().join("native");
    let cluster = Cluster::start(&bin, &target, Mode::Local).unwrap();
    let mut ws = cluster.workspace().unwrap();
    let mut runner = cluster.runner().unwrap();
    migrate(
        &mut ws,
        Store::LocalWorkspace,
        &root.join("framework/db/drizzle"),
    )
    .unwrap();
    migrate(
        &mut runner,
        Store::Runner,
        &root.join("framework/runner-db/drizzle"),
    )
    .unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    export(&root, &workspace, &a);
    export(&root, &profile.join("runner-pg"), &b);
    let refusal = |out: &Path, db: &mut Client| import(out, db).unwrap_err().to_string();
    assert_eq!(refusal(&a, &mut runner), "schema mismatch");
    runner
        .batch_execute("ALTER TABLE sessions ADD CONSTRAINT extra CHECK (id <> '')")
        .unwrap();
    assert_eq!(refusal(&b, &mut runner), "schema mismatch");
    runner
        .batch_execute("ALTER TABLE sessions DROP CONSTRAINT extra")
        .unwrap();
    ws.batch_execute("ALTER TABLE threads DISABLE TRIGGER threads_host_immutable_trg")
        .unwrap();
    assert_eq!(refusal(&a, &mut ws), "schema mismatch");
    ws.batch_execute("ALTER TABLE threads ENABLE TRIGGER threads_host_immutable_trg")
        .unwrap();
    runner
        .batch_execute(
            "INSERT INTO drizzle.__drizzle_migrations(hash,created_at) VALUES ('unexpected',1)",
        )
        .unwrap();
    assert_eq!(refusal(&b, &mut runner), "history mismatch");
    runner
        .batch_execute("DELETE FROM drizzle.__drizzle_migrations WHERE hash='unexpected'")
        .unwrap();
    let w = import(&a, &mut ws).unwrap();
    let r = import(&b, &mut runner).unwrap();
    for (m, min) in [(&w, 100), (&r, 10)] {
        let n: usize = m.values().map(|v| v.0).sum();
        println!("copied {n} rows across {} tables", m.len());
        assert!(n > min);
    }
    let sessions = b.join("sessions.rows");
    let rows = fs::read_to_string(&sessions).unwrap();
    // A file cut at a line boundary still parses, so only the source count and hash catch it.
    fs::write(&sessions, rows.split_once('\n').unwrap().1).unwrap();
    assert_eq!(refusal(&b, &mut runner), "row mismatch in sessions");
    fs::write(&sessions, "bad json\n").unwrap();
    assert!(import(&b, &mut runner).is_err());
    cluster.stop().unwrap();
    let cluster = Cluster::start(&bin, &target, Mode::Local).unwrap();
    let mut ws = cluster.workspace().unwrap();
    verify(&mut ws, &w).unwrap();
    let mut runner = cluster.runner().unwrap();
    verify(&mut runner, &r).unwrap();
    for (db, table) in [
        (&mut ws, "pending_workflow_events"),
        (&mut runner, "pending_session_reports"),
    ] {
        let row = db.query_one(&format!("SELECT nextval(pg_get_serial_sequence('{table}','sequence')), max(sequence)::bigint FROM {table}"), &[]).unwrap();
        assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1)), (4, 2));
    }
    cluster.stop().unwrap();
}
