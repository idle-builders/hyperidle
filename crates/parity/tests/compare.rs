//! The same requests to the old and the Rust server on the demo company.
//! `cases/` holds the requests, `recorded/` the old server's answers and
//! `open.txt` every known difference. See `tools/parity/record.sh`.
use hyperidle_parity::{BUILDER_KEY, FINN_KEY, MAYA_KEY, load, world, write_files};
use hyperidle_storage::{Store, migrate};
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The key that opens the server but belongs to no person.
const TEAM_KEY: &str = "parity-team-key";
/// Workers recording / comparing side by side, each with its own copy of the demo.
const RECORD_WORKERS: usize = 4;
const COMPARE_WORKERS: usize = 8;
/// A settled answer is the same this many times, this far apart.
const SETTLE_SAME: u32 = 3;
const SETTLE_EVERY: std::time::Duration = std::time::Duration::from_millis(200);
const SETTLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(15);

struct Case {
    area: String,
    name: String,
    steps: Vec<Value>,
}

struct Answer {
    status: u16,
    body: Value,
}

fn crate_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn cases() -> Vec<Case> {
    let mut files: Vec<_> = fs::read_dir(crate_dir().join("cases"))
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    files.sort();
    let mut all = Vec::new();
    for file in files {
        let area = file.file_stem().unwrap().to_str().unwrap().to_owned();
        let list: Vec<Value> = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        for case in list {
            all.push(Case {
                area: area.clone(),
                name: case["case"].as_str().unwrap().to_owned(),
                steps: case["steps"].as_array().unwrap().clone(),
            });
        }
    }
    assert!(!all.is_empty(), "no cases");
    all
}

/// The demo company loaded at one moment, with its files under a folder of its own.
struct Demo {
    folder: tempfile::TempDir,
    root: PathBuf,
    loaded: OffsetDateTime,
    world: Value,
}

impl Demo {
    fn new() -> Self {
        let folder = tempfile::Builder::new()
            .prefix("hiw.")
            .tempdir_in("/tmp")
            .unwrap();
        let root = folder.path().canonicalize().unwrap();
        // Keep demo timestamps well outside `<now>` (±1s around each case),
        // and aligned to whole milliseconds like the old server.
        let now = OffsetDateTime::now_utc() - time::Duration::seconds(60);
        let loaded = now
            .replace_nanosecond(now.millisecond() as u32 * 1_000_000)
            .unwrap();
        let world = world(loaded, &root).unwrap();
        write_files(&world, &root).unwrap();
        Demo {
            folder,
            root,
            loaded,
            world,
        }
    }
}

/// Sends the steps of a case in order, carrying named values from answer to answer.
async fn play(client: &reqwest::Client, address: &str, case: &Case) -> Vec<Answer> {
    let mut saved: Vec<(String, String)> = Vec::new();
    let mut answers = Vec::new();
    for step in &case.steps {
        let fill = |text: &str| {
            let mut order: Vec<_> = saved.iter().collect();
            order.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
            order
                .into_iter()
                .fold(text.to_owned(), |text, (name, value)| {
                    text.replace(&format!("${name}"), value)
                })
        };
        let (method, path) = match step["action"].as_str() {
            Some(action) => ("POST", format!("/api/actions/{action}")),
            None => ("GET", fill(step["path"].as_str().unwrap())),
        };
        let method = step["method"].as_str().unwrap_or(method);
        // Too long to write out: each named place in the input is a text repeated.
        let mut input = step.get("input").cloned();
        for (pointer, long) in step["long"].as_object().into_iter().flatten() {
            let text = long[0]
                .as_str()
                .unwrap()
                .repeat(long[1].as_u64().unwrap() as usize);
            *input.as_mut().unwrap().pointer_mut(pointer).unwrap() = text.into();
        }
        let send = async || {
            let mut request =
                client.request(method.parse().unwrap(), format!("http://{address}{path}"));
            let key = match step["as"].as_str().unwrap() {
                "finn" => Some(FINN_KEY),
                "maya" => Some(MAYA_KEY),
                "builder" => Some(BUILDER_KEY),
                "nobody" => Some(TEAM_KEY),
                "wrong" => Some("parity-wrong-key"),
                "none" => None,
                who => panic!("unknown asker {who}"),
            };
            if let Some(key) = key {
                request = request.header("X-API-Key", key);
            }
            if let Some(run) = step.get("run") {
                request = request.header("X-HyperIdle-Run", fill(&run.to_string()));
            }
            if let Some(raw) = step["raw"].as_str() {
                request = request
                    .header("Content-Type", step["type"].as_str().unwrap())
                    .body(raw.to_owned());
            } else if let Some(input) = &input {
                request = request
                    .header("Content-Type", "application/json")
                    .body(fill(&input.to_string()));
            }
            let response = request.send().await.unwrap();
            let status = response.status().as_u16();
            let text = response.text().await.unwrap();
            let body = serde_json::from_str(&text).unwrap_or_else(|_| json!({"notJson": text}));
            Answer { status, body }
        };
        let mut answer = send().await;
        // Both servers do some of a write's work after answering it. A read
        // that shows it is asked until the answer has stopped changing.
        if step["settle"] == true {
            let mut same = 0;
            let until = tokio::time::Instant::now() + SETTLE_LIMIT;
            while same < SETTLE_SAME && tokio::time::Instant::now() < until {
                tokio::time::sleep(SETTLE_EVERY).await;
                let next = send().await;
                same = if next.status == answer.status && next.body == answer.body {
                    same + 1
                } else {
                    0
                };
                answer = next;
            }
            assert!(same == SETTLE_SAME, "{}: never settled", case.name);
        }
        let body = &answer.body;
        if let Some(save) = step["save"].as_object() {
            for (name, pointer) in save {
                let value = body.pointer(pointer.as_str().unwrap());
                let value = value.and_then(Value::as_str);
                // A refused write leaves nothing to carry; the answers show it.
                saved.retain(|(known, _)| known != name);
                saved.push((name.clone(), value.unwrap_or("missing").to_owned()));
            }
        }
        answers.push(answer);
    }
    answers
}

/// What differs from run to run, written so that both sides can be compared:
/// times as the distance from loading or as `now`, and ids made during the case
/// by the order they first appear.
struct Smooth<'a> {
    demo: &'a Demo,
    known: &'a HashSet<String>,
    started: OffsetDateTime,
    ended: OffsetDateTime,
    made: Vec<String>,
}

/// Returns `(hex_run, id_len)` at the start of `text`. Only random ids (UUIDs,
/// 32/64-hex hashes/keys) are smoothed; 24-hex plugin ids and shorter hex stay literal.
fn id_span(text: &str) -> (usize, usize) {
    let hex = text
        .bytes()
        .take_while(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        .count();
    let len = if is_uuid(text) {
        36
    } else if hex == 32 || hex == 64 {
        hex
    } else {
        0
    };
    (hex, len)
}

fn known_ids(world: &Value) -> HashSet<String> {
    let text = world.to_string();
    let mut ids = HashSet::new();
    let mut at = 0;
    while at < text.len() {
        let (hex, len) = id_span(&text[at..]);
        if len > 0 {
            ids.insert(text[at..at + len].to_owned());
            at += len;
        } else {
            at += if hex > 0 {
                hex
            } else {
                text[at..].chars().next().unwrap().len_utf8()
            };
        }
    }
    ids
}

impl Smooth<'_> {
    fn value(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.text(text)),
            Value::Array(list) => list.iter().map(|v| self.value(v)).collect(),
            Value::Object(map) => map
                .iter()
                .map(|(key, v)| (key.clone(), self.value(v)))
                .collect::<Map<_, _>>()
                .into(),
            other => other.clone(),
        }
    }

    fn text(&mut self, text: &str) -> String {
        let text = text.replace(self.demo.root.to_str().unwrap(), "$ROOT");
        let mut out = String::new();
        let mut at = 0;
        while at < text.len() {
            if let Some(time) = self.time(&text[at..]) {
                out.push_str(&time);
                at += "0000-00-00T00:00:00.000Z".len();
                continue;
            }
            let (hex, length) = id_span(&text[at..]);
            if length > 0 {
                let id = &text[at..at + length];
                if !self.known.contains(id) {
                    let number = match self.made.iter().position(|m| m == id) {
                        Some(found) => found,
                        None => {
                            self.made.push(id.to_owned());
                            self.made.len() - 1
                        }
                    };
                    out.push_str(&format!("<id {}>", number + 1));
                    at += length;
                    continue;
                }
            }
            let next = if hex > 0 {
                hex
            } else {
                text[at..].chars().next().unwrap().len_utf8()
            };
            out.push_str(&text[at..at + next]);
            at += next;
        }
        out
    }

    fn time(&self, text: &str) -> Option<String> {
        let shape = text.get(..24)?;
        if !shape.ends_with('Z') || shape.as_bytes()[19] != b'.' {
            return None;
        }
        let time = OffsetDateTime::parse(shape, &Rfc3339).ok()?;
        let second = time::Duration::SECOND;
        if time >= self.started - second && time <= self.ended + second {
            return Some("<now>".to_owned());
        }
        let distance = (time - self.demo.loaded).whole_milliseconds();
        let sign = if distance < 0 { '-' } else { '+' };
        let ms = distance.unsigned_abs();
        Some(format!(
            "<load{sign}{}d {:02}:{:02}:{:02}.{:03}>",
            ms / 86_400_000,
            ms / 3_600_000 % 24,
            ms / 60_000 % 60,
            ms / 1000 % 60,
            ms % 1000
        ))
    }
}

fn is_uuid(text: &str) -> bool {
    text.len() >= 36
        && text.bytes().take(36).enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

fn smoothed(
    demo: &Demo,
    known: &HashSet<String>,
    started: OffsetDateTime,
    answers: Vec<Answer>,
) -> Vec<(u16, Value)> {
    let mut smooth = Smooth {
        demo,
        known,
        started,
        ended: OffsetDateTime::now_utc(),
        made: Vec::new(),
    };
    answers
        .into_iter()
        .map(|mut a| {
            order_ties(&mut a.body, started, &smooth.made);
            (a.status, smooth.value(&a.body))
        })
        .collect()
}

/// One change can put several rows in the bell at the same instant. Both servers
/// order those by random row id, so order them by what they are about.
fn order_ties(body: &mut Value, started: OffsetDateTime, made: &[String]) {
    let Some(rows) = body
        .pointer_mut("/data/inbox")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for tied in rows.chunk_by_mut(|a, b| a["createdAt"] == b["createdAt"]) {
        let made_now = tied[0]["createdAt"]
            .as_str()
            .and_then(|at| OffsetDateTime::parse(at, &Rfc3339).ok())
            .is_some_and(|at| at >= started - time::Duration::SECOND);
        if made_now {
            tied.sort_by_key(|row| {
                let obj = row["objectId"].as_str().unwrap_or("");
                let key = match made.iter().position(|m| m == obj) {
                    Some(i) => format!("<id {:04}>", i + 1),
                    None => obj.to_owned(),
                };
                format!("{} {key}", row["reason"])
            });
        }
    }
}

// ── recording the old server ─────────────────────────────────────────────

struct OldServer {
    process: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    log: PathBuf,
}

impl OldServer {
    fn start(old: &Path, demo: &Demo) -> Self {
        fs::write(
            demo.folder.path().join("world.json"),
            demo.world.to_string(),
        )
        .unwrap();
        let script = crate_dir().join("../../tools/parity/old-server.mjs");
        let mut process = Command::new(old.join("node_modules/.bin/tsx"))
            .arg(script)
            .arg(old)
            .arg(&demo.root)
            // tsx reads the old checkout's settings from here.
            .current_dir(old)
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap())
            .env("HOME", &demo.root)
            .env("HYPERIDLE_API_KEY", TEAM_KEY)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(fs::File::create(demo.folder.path().join("old-server.log")).unwrap())
            .spawn()
            .unwrap();
        OldServer {
            input: process.stdin.take().unwrap(),
            output: BufReader::new(process.stdout.take().unwrap()),
            log: demo.folder.path().join("old-server.log"),
            process,
        }
    }

    /// Starts a server on a fresh copy, or stops the running one.
    fn turn(&mut self) -> String {
        writeln!(self.input).unwrap();
        loop {
            let mut line = String::new();
            assert!(
                self.output.read_line(&mut line).unwrap() > 0,
                "the old server stopped:\n{}",
                fs::read_to_string(&self.log).unwrap_or_default()
            );
            if let Some(said) = line.strip_prefix("PARITY ") {
                return said.trim().to_owned();
            }
        }
    }
}

fn record_share(old: &Path, cases: &[&Case]) -> Vec<Vec<Value>> {
    let demo = Demo::new();
    let known = known_ids(&demo.world);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = reqwest::Client::new();
    let mut server = OldServer::start(old, &demo);
    let mut recorded = Vec::new();
    for case in cases {
        let started = OffsetDateTime::now_utc();
        let port = server.turn();
        let answers = runtime.block_on(play(&client, &format!("127.0.0.1:{port}"), case));
        server.turn();
        let answers = smoothed(&demo, &known, started, answers);
        recorded.push(
            case.steps
                .iter()
                .zip(answers)
                .map(|(step, (status, body))| json!({"request": step, "status": status, "body": body}))
                .collect(),
        );
    }
    drop(server.input);
    assert!(server.process.wait().unwrap().success());
    recorded
}

#[test]
#[ignore = "writes recorded/ from the old checkout in HYPERIDLE_PARITY_OLD"]
fn record() {
    let Some(old) = env::var_os("HYPERIDLE_PARITY_OLD") else {
        return;
    };
    let old = PathBuf::from(old).canonicalize().unwrap();
    let cases = cases();
    let shares: Vec<Vec<&Case>> = (0..RECORD_WORKERS)
        .map(|worker| cases.iter().skip(worker).step_by(RECORD_WORKERS).collect())
        .collect();
    let answers: Vec<_> = std::thread::scope(|scope| {
        let workers: Vec<_> = shares
            .iter()
            .map(|share| scope.spawn(|| record_share(&old, share)))
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });

    let folder = crate_dir().join("recorded");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir(&folder).unwrap();
    let package: Value = serde_json::from_str(
        &fs::read_to_string(old.join("applications/desktop/package.json")).unwrap(),
    )
    .unwrap();
    fs::write(folder.join("version"), package["version"].as_str().unwrap()).unwrap();
    let areas: BTreeSet<_> = cases.iter().map(|c| c.area.as_str()).collect();
    for area in areas {
        // One case on a line: small, and a changed case is one changed line.
        let entries: Vec<String> = cases
            .iter()
            .enumerate()
            .filter(|(_, case)| case.area == area)
            .map(|(i, case)| {
                json!({
                    "case": case.name,
                    "steps": answers[i % RECORD_WORKERS][i / RECORD_WORKERS],
                })
                .to_string()
            })
            .collect();
        let text = format!("[\n{}\n]\n", entries.join(",\n"));
        fs::write(folder.join(format!("{area}.json")), text).unwrap();
    }
}

// ── comparing the Rust server ────────────────────────────────────────────

/// A short form of a value; a cut one carries a mark of the whole.
fn short(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return "(missing)".to_owned();
    };
    let text = value.to_string();
    if text.chars().count() <= 60 {
        return text;
    }
    let mark = text.bytes().fold(0x811c_9dc5_u32, |hash, b| {
        (hash ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    let start: String = text.chars().take(60).collect();
    format!("{start}…#{mark:08x}")
}

struct Diff {
    line: String,
    case: String,
    step: usize,
    path: String,
    old: String,
    new: String,
}

fn format_full(value: Option<&Value>) -> String {
    match value {
        Some(v) => v.to_string(),
        None => "(missing)".to_owned(),
    }
}

fn differences(
    case: &str,
    step: usize,
    path: &str,
    old: Option<&Value>,
    new: Option<&Value>,
    out: &mut Vec<Diff>,
) {
    match (old, new) {
        (Some(Value::Object(a)), Some(Value::Object(b))) => {
            let keys: BTreeSet<_> = a.keys().chain(b.keys()).collect();
            for key in keys {
                differences(
                    case,
                    step,
                    &format!("{path}.{key}"),
                    a.get(key),
                    b.get(key),
                    out,
                );
            }
        }
        (Some(Value::Array(a)), Some(Value::Array(b))) => {
            for i in 0..a.len().max(b.len()) {
                differences(case, step, &format!("{path}[{i}]"), a.get(i), b.get(i), out);
            }
        }
        _ if old != new => out.push(Diff {
            line: format!("{case}\t{step}\t{path}\t{}\t{}", short(old), short(new)),
            case: case.to_owned(),
            step,
            path: path.to_owned(),
            old: format_full(old),
            new: format_full(new),
        }),
        _ => {}
    }
}

/// Prepares one worker's schema (migrated, seeded, dirty-tracked) and resets only
/// the tables each write case actually touched (plus any FK dependents) from `seed`.
struct Reload {
    restore: HashMap<String, String>,
    dependents: HashMap<String, Vec<String>>,
}

impl Reload {
    fn setup(db: &mut postgres::Client, schema: &str, seed_schema: &str, demo: &Demo) -> Self {
        let migrations = crate_dir().join("../../framework/db/drizzle");
        db.batch_execute(&format!(
            "CREATE SCHEMA {schema}; CREATE SCHEMA {seed_schema}; SET search_path TO {schema}"
        ))
        .unwrap();
        migrate(db, Store::SharedWorkspace, &migrations).unwrap();
        load(db, &demo.world, "workspace").unwrap();
        let mut restore = HashMap::new();
        for (table, rows) in demo.world["workspace"].as_object().unwrap() {
            let cols = rows[0]
                .as_object()
                .unwrap()
                .keys()
                .map(|c| format!("\"{c}\""))
                .collect::<Vec<_>>()
                .join(",");
            restore.insert(
                table.clone(),
                format!(
                    "INSERT INTO \"{table}\"({cols}) SELECT {cols} FROM {seed_schema}.\"{table}\";"
                ),
            );
        }
        let mut dependents: HashMap<String, Vec<String>> = HashMap::new();
        for row in db
            .query(
                "SELECT p.relname, c.relname FROM pg_constraint fk
                 JOIN pg_class c ON c.oid = fk.conrelid
                 JOIN pg_class p ON p.oid = fk.confrelid
                 JOIN pg_namespace n ON n.oid = c.relnamespace
                 WHERE fk.contype = 'f' AND n.nspname = current_schema()",
                &[],
            )
            .unwrap()
        {
            dependents.entry(row.get(0)).or_default().push(row.get(1));
        }
        let tables: Vec<String> = db
            .query(
                "SELECT tablename FROM pg_tables WHERE schemaname = current_schema()
                 AND tablename <> '__drizzle_migrations'",
                &[],
            )
            .unwrap()
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        let mut setup_sql = String::from(
            "CREATE TABLE _dirty(name text PRIMARY KEY);
             CREATE FUNCTION _mark_dirty() RETURNS trigger LANGUAGE plpgsql AS $$
             BEGIN INSERT INTO _dirty VALUES (TG_TABLE_NAME) ON CONFLICT DO NOTHING; RETURN NULL; END $$;",
        );
        for table in &tables {
            if restore.contains_key(table) {
                setup_sql.push_str(&format!(
                    "CREATE TABLE {seed_schema}.\"{table}\" AS TABLE {schema}.\"{table}\";"
                ));
            }
            setup_sql.push_str(&format!(
                "CREATE TRIGGER _dirty AFTER INSERT OR UPDATE OR DELETE
                 ON \"{table}\" FOR EACH STATEMENT EXECUTE FUNCTION _mark_dirty();"
            ));
        }
        db.batch_execute(&setup_sql).unwrap();
        Reload {
            restore,
            dependents,
        }
    }

    async fn reset_if_dirty(&self, db: &mut tokio_postgres::Client) {
        let mut queue: Vec<String> = db
            .query("SELECT name FROM _dirty", &[])
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.get(0))
            .collect();
        if queue.is_empty() {
            return;
        }
        let mut dirty = BTreeSet::new();
        while let Some(table) = queue.pop() {
            if dirty.insert(table.clone())
                && let Some(children) = self.dependents.get(&table)
            {
                queue.extend(children.iter().cloned());
            }
        }
        let list: String = dirty
            .iter()
            .map(|t| format!("\"{t}\""))
            .collect::<Vec<_>>()
            .join(",");
        let mut sql = format!(
            "BEGIN; SET LOCAL session_replication_role = replica; TRUNCATE {list} RESTART IDENTITY;"
        );
        for table in &dirty {
            if let Some(insert) = self.restore.get(table) {
                sql.push_str(insert);
            }
        }
        sql.push_str("DELETE FROM _dirty; COMMIT;");
        db.batch_execute(&sql).await.unwrap();
    }
}

/// Runs cases pulled from a shared work queue against one reused Rust server
/// in its own PostgreSQL schema.
fn compare_worker(
    url: &str,
    db_name: &str,
    worker: usize,
    version: &str,
    cases: &[Case],
    next: &AtomicUsize,
) -> Vec<(usize, Vec<(u16, Value)>)> {
    let demo = Demo::new();
    let known = known_ids(&demo.world);
    let schema = format!("w{worker}");
    let seed_schema = format!("seed_{worker}");
    let mut sync_cfg: postgres::Config = url.parse().unwrap();
    sync_cfg.dbname(db_name);
    let mut sync_db = sync_cfg.connect(postgres::NoTls).unwrap();
    let reload = Reload::setup(&mut sync_db, &schema, &seed_schema, &demo);
    drop(sync_db);

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let http = reqwest::Client::new();
    runtime.block_on(async {
        let (db, connection) = url
            .parse::<tokio_postgres::Config>()
            .unwrap()
            .dbname(db_name)
            .connect(tokio_postgres::NoTls)
            .await
            .unwrap();
        let driver = tokio::spawn(connection);
        db.batch_execute(&format!("SET search_path TO {schema}"))
            .await
            .unwrap();
        let db = std::sync::Arc::new(tokio::sync::RwLock::new(db));
        let inbox = hyperidle_server::Inbox::new(db.clone());
        // As the host starts it.
        let app = hyperidle_server::router(inbox.clone(), TEAM_KEY, version)
            .unwrap()
            .layer(axum::Extension(hyperidle_server::BundledPlugins(
                crate_dir().join("../../plugins"),
            )))
            .layer(axum::Extension(hyperidle_server::PluginStorage {
                base: demo.root.join("installed-plugins"),
                shared: false,
            }));
        inbox.end_abandoned_huddles().await.unwrap();
        let (stop_clock, clock) = tokio::sync::oneshot::channel();
        let (stop_events, events) = tokio::sync::oneshot::channel();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let serve = async { axum::serve(listener, app).await.unwrap() };
        let work = async {
            let mut results = Vec::new();
            loop {
                let idx = next.fetch_add(1, Ordering::Relaxed);
                let Some(case) = cases.get(idx) else { break };
                let started = OffsetDateTime::now_utc();
                let answers = play(&http, &address, case).await;
                results.push((idx, smoothed(&demo, &known, started, answers)));
                reload.reset_if_dirty(&mut *db.write().await).await;
                if case.steps.iter().any(|s| s["action"] == "edit_plugin") {
                    let _ = fs::remove_dir_all(demo.root.join("installed-plugins"));
                    for (name, body) in demo.world["files"].as_object().unwrap() {
                        if name.starts_with("installed-plugins/") {
                            let path = demo.root.join(name);
                            fs::create_dir_all(path.parent().unwrap()).unwrap();
                            fs::write(path, body.as_str().unwrap()).unwrap();
                        }
                    }
                }
            }
            let _ = stop_clock.send(());
            let _ = stop_events.send(());
            results
        };
        let background = async {
            tokio::join!(
                inbox.run_workflows_until(clock),
                inbox.run_events_until(events),
            )
        };
        tokio::pin!(work, background);
        let results = tokio::select! {
            _ = serve => unreachable!(),
            (results, _) = async { tokio::join!(&mut work, &mut background) } => results,
        };
        driver.abort();
        results
    })
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn the_rust_server_answers_as_the_old_one_did() {
    let url = env::var("HYPERIDLE_TEST_PG").unwrap();
    let cases = cases();
    let workers = COMPARE_WORKERS.min(cases.len());
    let db_name = format!("parity_compare_{}", std::process::id());
    let mut admin = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    admin
        .batch_execute(&format!("CREATE DATABASE {db_name}"))
        .unwrap();

    let version = fs::read_to_string(crate_dir().join("recorded/version")).unwrap();
    let next = AtomicUsize::new(0);
    let mut answers: Vec<_> = std::thread::scope(|scope| {
        let (url, db_name, version, cases, next) = (&url, &db_name, &version, &cases, &next);
        let handles: Vec<_> = (0..workers)
            .map(|w| scope.spawn(move || compare_worker(url, db_name, w, version, cases, next)))
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    answers.sort_by_key(|(idx, _)| *idx);

    admin
        .batch_execute(&format!("DROP DATABASE {db_name} WITH (FORCE)"))
        .unwrap();

    let mut diffs = Vec::new();
    let mut recorded = Map::new();
    for (case, (_, got)) in cases.iter().zip(answers) {
        let entries = recorded.entry(case.area.clone()).or_insert_with(|| {
            let file = crate_dir().join(format!("recorded/{}.json", case.area));
            serde_json::from_str(&fs::read_to_string(file).expect("record again")).unwrap()
        });
        let old = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["case"] == case.name.as_str())
            .and_then(|e| e["steps"].as_array())
            .filter(|steps| steps.iter().map(|s| &s["request"]).eq(&case.steps))
            .unwrap_or_else(|| panic!("record again: {}/{}", case.area, case.name));
        let label = format!("{}/{}", case.area, case.name);
        for (step, (old, (status, body))) in old.iter().zip(got).enumerate() {
            let status = json!(status);
            differences(
                &label,
                step + 1,
                "status",
                Some(&old["status"]),
                Some(&status),
                &mut diffs,
            );
            differences(
                &label,
                step + 1,
                "body",
                Some(&old["body"]),
                Some(&body),
                &mut diffs,
            );
        }
    }

    let list = crate_dir().join("open.txt");
    if env::var_os("HYPERIDLE_PARITY_ACCEPT").is_some() {
        let text: String = diffs.iter().map(|d| format!("{}\n", d.line)).collect();
        fs::write(list, text).unwrap();
        return;
    }
    let text = fs::read_to_string(list).unwrap_or_default();
    let listed: BTreeSet<&str> = text.lines().collect();
    let found: BTreeSet<&str> = diffs.iter().map(|d| d.line.as_str()).collect();
    let new: Vec<_> = diffs
        .iter()
        .filter(|d| !listed.contains(d.line.as_str()))
        .collect();
    let gone: Vec<_> = listed.difference(&found).collect();
    let hint = if new.is_empty() {
        "\nAfter a fix: HYPERIDLE_PARITY_ACCEPT=1"
    } else {
        ""
    };
    assert!(
        new.is_empty() && gone.is_empty(),
        "{} new differences:\n{}\n{} listed ones gone (case\\tstep\\tpath\\told\\tnew):\n{}{hint}",
        new.len(),
        new.iter()
            .take(20)
            .map(|d| format!(
                "  {} step {} {}\n    old: {}\n    new: {}",
                d.case, d.step, d.path, d.old, d.new
            ))
            .collect::<Vec<_>>()
            .join("\n"),
        gone.len(),
        gone.iter()
            .take(20)
            .map(|l| format!("  {l}"))
            .collect::<Vec<_>>()
            .join("\n"),
    );
}
