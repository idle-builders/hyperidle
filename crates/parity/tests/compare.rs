//! The same requests to the old and the Rust server on the demo company.
//! `cases/` holds the requests, `recorded/` the old server's answers and
//! `open.txt` every known difference. See `tools/parity/record.sh`.
//!
//! A case is steps in order. A step asks (`action` or `path`, `as`, `input`,
//! `long`, `run`, `settle`, `save`), or prepares files under `$ROOT/case`
//! (`write` with `text`, `remove`, `shell` in `in`). `"empty": true` starts
//! with no one there.
use hyperidle_domain::{
    dates::{DAY, from_unix_nanos, parse_rfc3339, unix_nanos, utc},
    log::timestamp,
};
use hyperidle_http::{Client, ClientRequest as Request};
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
    time::{Duration, SystemTime},
};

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
    empty: bool,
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
                empty: case["empty"].as_bool().unwrap_or(false),
            });
        }
    }
    assert!(!all.is_empty(), "no cases");
    all
}

/// The demo company loaded at one moment, with its files under a folder of its own.
struct Demo {
    folder: hyperidle_domain::temp::TempDir,
    root: PathBuf,
    loaded: SystemTime,
    world: Value,
}

impl Demo {
    fn new() -> Self {
        let folder = hyperidle_domain::temp::TempDir::with_prefix("/tmp", "hiw.").unwrap();
        let root = folder.path().canonicalize().unwrap();
        // Keep demo timestamps well outside `<now>` (±1s around each case),
        // and aligned to whole milliseconds like the old server.
        let now = SystemTime::now() - Duration::from_secs(60);
        let loaded = from_unix_nanos(unix_nanos(now) / 1_000_000 * 1_000_000);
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

/// The moment an RFC 3339 text names.
fn moment(text: &str) -> Option<SystemTime> {
    parse_rfc3339(text).map(|(at, _)| at)
}

/// Sends the steps of a case in order, carrying named values from answer to answer.
async fn play(client: &Client, address: &str, root: &Path, case: &Case) -> Vec<Answer> {
    let _ = fs::remove_dir_all(root.join("case"));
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
                .replace("$ROOT", root.to_str().unwrap())
        };
        if let Some(status) = prepare(root, step, &fill) {
            answers.push(Answer {
                status,
                body: Value::Null,
            });
            continue;
        }
        let (method, path) = match step["action"].as_str() {
            Some(action) => ("POST", format!("/api/actions/{action}")),
            None => ("GET", fill(step["path"].as_str().unwrap())),
        };
        let method = match step["method"].as_str().unwrap_or(method) {
            "GET" => "GET",
            "POST" => "POST",
            "PUT" => "PUT",
            "PATCH" => "PATCH",
            "DELETE" => "DELETE",
            "HEAD" => "HEAD",
            "OPTIONS" => "OPTIONS",
            other => panic!("unknown method {other}"),
        };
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
            let mut request = Request::new(method, format!("http://{address}{path}"));
            let key: Option<String> = match step["as"].as_str().unwrap() {
                "finn" => Some(FINN_KEY.to_owned()),
                "maya" => Some(MAYA_KEY.to_owned()),
                "builder" => Some(BUILDER_KEY.to_owned()),
                "nobody" => Some(TEAM_KEY.to_owned()),
                "wrong" => Some("parity-wrong-key".to_owned()),
                "none" => None,
                who if who.starts_with('$') => Some(fill(who)),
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
            let response = client.send(&request).await.unwrap();
            let status = response.status();
            let text = response.bytes(usize::MAX).await.unwrap();
            let text = String::from_utf8_lossy(&text);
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

/// Does a step that only prepares files, and says how it ended.
fn prepare(root: &Path, step: &Value, fill: &impl Fn(&str) -> String) -> Option<u16> {
    let under = |name: &str| {
        let path = root.join("case").join(name);
        assert!(!name.contains(".."), "{name}");
        path
    };
    if let Some(name) = step["write"].as_str() {
        let path = under(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, fill(step["text"].as_str().unwrap())).unwrap();
    } else if let Some(name) = step["remove"].as_str() {
        let _ = fs::remove_dir_all(under(name));
    } else if let Some(command) = step["shell"].as_str() {
        let folder = under(step["in"].as_str().unwrap_or(""));
        fs::create_dir_all(&folder).unwrap();
        let status = Command::new("/bin/sh")
            .args(["-ec", command])
            .current_dir(folder)
            .env_clear()
            .env("PATH", env::var_os("PATH").unwrap())
            .env("HOME", root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Finn Olsen")
            .env("GIT_AUTHOR_EMAIL", "finn@northwind.test")
            .env("GIT_COMMITTER_NAME", "Finn Olsen")
            .env("GIT_COMMITTER_EMAIL", "finn@northwind.test")
            .status()
            .unwrap();
        // A server that did not write what the command works on shows it here.
        return Some(if status.success() { 0 } else { 1 });
    } else {
        return None;
    }
    Some(0)
}

/// What differs from run to run, written so that both sides can be compared:
/// times as the distance from loading or as `now`, and ids made during the case
/// by the order they first appear.
struct Smooth<'a> {
    demo: &'a Demo,
    known: &'a HashSet<String>,
    started: SystemTime,
    ended: SystemTime,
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
                .map(|(key, v)| {
                    if key == "nextRunAt"
                        && let Some(schedule) = map.get("schedule").and_then(Value::as_str)
                        && let Some(next) = v.as_str().and_then(moment)
                        && let Some(label) = self.calendar_slot(schedule, next)
                    {
                        return (key.clone(), json!(label));
                    }
                    (key.clone(), self.field(key, v))
                })
                .collect::<Map<_, _>>()
                .into(),
            other => other.clone(),
        }
    }

    // Independent expectations for the calendar-dependent fixtures. A later
    // legal slot still fails if the server skipped the first one.
    fn calendar_slot(&self, schedule: &str, next: SystemTime) -> Option<String> {
        let (days, hour, minutes, label): (&[u8], u8, &[u8], &str) = match schedule {
            "0 9 * * MON,thu" => (&[1, 4], 9, &[0], "one of MON,thu 09:00"),
            "0 12 * * 2-4" => (&[2, 3, 4], 12, &[0], "Tue-Thu 12:00"),
            "*/15 8 * * 3" => (&[3], 8, &[0, 15, 30, 45], "Wednesday 08:*/15"),
            "30 9 1 6 *" => (&[], 9, &[30], "06-01 09:30"),
            _ => return None,
        };
        let midnight = |at: SystemTime| {
            let day = DAY.as_nanos() as i128;
            from_unix_nanos(unix_nanos(at).div_euclid(day) * day)
        };
        let mut date = midnight(self.started);
        let last = midnight(self.ended) + DAY * if days.is_empty() { 366 } else { 7 };
        while date <= last {
            let on = utc(date);
            let matches = if days.is_empty() {
                on.month == 6 && on.day == 1
            } else {
                // Monday is 1 and Sunday 7.
                days.contains(&((on.weekday + 6) % 7 + 1))
            };
            if matches {
                for &minute in minutes {
                    let of_day = u64::from(hour) * 3600 + u64::from(minute) * 60;
                    let slot = date + Duration::from_secs(of_day);
                    if slot > self.started && (slot == next || slot > self.ended) {
                        return Some(if slot == next {
                            format!("<cron {label}>")
                        } else {
                            timestamp(next)
                        });
                    }
                }
            }
            date += DAY;
        }
        None
    }

    /// The socket token and its end are new each time. Neither server orders
    /// `follows` (so PostgreSQL flips updated rows between index and seq scans),
    /// and the old one does not order workflows (new ones land anywhere).
    fn field(&mut self, key: &str, value: &Value) -> Value {
        match (key, value) {
            ("follows", Value::Array(list)) => {
                let mut list: Vec<&Value> = list.iter().collect();
                list.sort_by_cached_key(|f| {
                    let obj = f["objectId"].as_str().unwrap_or("");
                    let key = match self.made.iter().position(|m| m == obj) {
                        Some(i) => format!("<id {:04}>", i + 1),
                        None => obj.to_owned(),
                    };
                    (
                        f["event"].as_str().unwrap_or("").to_owned(),
                        key,
                        f["paused"].as_bool().unwrap_or(false),
                    )
                });
                list.into_iter().map(|v| self.value(v)).collect()
            }
            ("data", Value::Array(list))
                if !list.is_empty()
                    && list.iter().all(|w| w.get("steps").is_some())
                    && list.iter().any(|w| {
                        w["id"]
                            .as_str()
                            .is_some_and(|id| is_uuid(id) && !self.known.contains(id))
                    }) =>
            {
                let mut list: Vec<&Value> = list.iter().collect();
                list.sort_by_cached_key(|w| {
                    (
                        w.get("name").map(Value::to_string),
                        w.get("teamId").map(Value::to_string),
                    )
                });
                list.into_iter().map(|v| self.value(v)).collect()
            }
            ("token", Value::String(token)) if token.len() > 40 => {
                json!(format!("<token of {}>", token.len()))
            }
            ("expiresAt", Value::Number(end)) => {
                let now = unix_nanos(self.started) / 1_000_000;
                let ahead = (end.as_f64().unwrap() - now as f64) / 10_000.0;
                json!(format!("<now+{}s>", ahead.round() * 10.0))
            }
            _ => self.value(value),
        }
    }

    fn text(&mut self, text: &str) -> String {
        let mut text = text.replace(self.demo.root.to_str().unwrap(), "$ROOT");
        // The folder a plugin is unpacked into ends in six random letters.
        let mut from = 0;
        while let Some(found) = text[from..].find("/tmp/hi-plugin-") {
            from += found + "/tmp/hi-plugin-".len();
            if text.get(from..from + 6).is_some() {
                text.replace_range(from..from + 6, "XXXXXX");
            }
        }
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
        let time = moment(shape)?;
        let second = Duration::from_secs(1);
        if time >= self.started - second && time <= self.ended + second {
            return Some("<now>".to_owned());
        }
        // A schedule's next moment follows the calendar, not the loading.
        if shape.ends_with(":00.000Z") && time > self.ended {
            let at = utc(time);
            let (hour, minute) = (at.hour, at.minute);
            return Some(if time > self.ended + DAY * 8 {
                format!("<cron {:02}-{:02} {hour:02}:{minute:02}>", at.month, at.day)
            } else {
                const DAYS: [&str; 7] = [
                    "Sunday",
                    "Monday",
                    "Tuesday",
                    "Wednesday",
                    "Thursday",
                    "Friday",
                    "Saturday",
                ];
                let day = DAYS[usize::from(at.weekday)];
                format!("<cron {day} {hour:02}:{minute:02}>")
            });
        }
        let distance = (unix_nanos(time) - unix_nanos(self.demo.loaded)) / 1_000_000;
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
    started: SystemTime,
    answers: Vec<Answer>,
) -> Vec<(u16, Value)> {
    let mut smooth = Smooth {
        demo,
        known,
        started,
        ended: SystemTime::now(),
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
fn order_ties(body: &mut Value, started: SystemTime, made: &[String]) {
    let Some(rows) = body
        .pointer_mut("/data/inbox")
        .and_then(Value::as_array_mut)
    else {
        return;
    };
    for tied in rows.chunk_by_mut(|a, b| a["createdAt"] == b["createdAt"]) {
        let made_now = tied[0]["createdAt"]
            .as_str()
            .and_then(moment)
            .is_some_and(|at| at >= started - Duration::from_secs(1));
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

/// The old server lists what a plugin added in the order it was written, except
/// that a row it wrote again (edited or restored) sits wherever its database put
/// it. Only those rows are moved to the end, on both sides, in one order.
fn rewritten_parts(steps: &[Value], body: &mut Value) {
    let restored: Vec<&Value> = steps
        .iter()
        .filter_map(|step| step.pointer("/input/restore/contribution"))
        .collect();
    let plugins = match body.get_mut("data") {
        Some(Value::Array(list)) => list.iter_mut().collect(),
        one => one.into_iter().collect::<Vec<_>>(),
    };
    for plugin in plugins {
        if let Some(parts) = plugin
            .get_mut("contributions")
            .and_then(Value::as_array_mut)
        {
            parts.sort_by_cached_key(|part| {
                (!part["detachedAt"].is_null() || restored.contains(&&part["entityId"]))
                    .then(|| part["entityId"].to_string())
            });
        }
    }
}

/// Threads asked for by id come back in whatever order the old database held them:
/// who asks looks them up by id.
fn by_id(request: &Value, body: &mut Value) {
    if request["action"] == "search_threads"
        && request["input"]["ids"].is_array()
        && let Some(list) = body["data"].as_array_mut()
    {
        list.sort_by_cached_key(|thread| thread["id"].to_string());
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
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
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
    fn turn(&mut self, world: &str) -> String {
        writeln!(self.input, "{world}").unwrap();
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
    let client = Client::default();
    let mut server = OldServer::start(old, &demo);
    let mut recorded = Vec::new();
    for case in cases {
        let started = SystemTime::now();
        let port = server.turn(if case.empty { "empty" } else { "" });
        let address = format!("127.0.0.1:{port}");
        let answers = runtime.block_on(play(&client, &address, &demo.root, case));
        server.turn("");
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

/// On single-connection PGlite, a 1-level parent with a review line happened to
/// insert its ship-confirmation card between `open_task`'s ancestor read and its
/// ask read, giving `need: "review"` while `state` was still untouched. On real
/// PostgreSQL and on deeper trees the old server answers `need: null`.
fn timing_accident(
    case: &str,
    step: usize,
    path: &str,
    old: Option<&Value>,
    new: Option<&Value>,
) -> bool {
    step == 3
        && path == "body.data.ancestors[0].need"
        && old.and_then(Value::as_str) == Some("review")
        && new == Some(&Value::Null)
        && matches!(
            case,
            "edit_task/parent with a review line asks to ship"
                | "edit_task/approving the ship card finishes the parent"
                | "edit_task/ship card rejected then another part"
                | "edit_task/ship card rejected then a part stopped"
                | "edit_task/ship card not asked twice while open"
                | "edit_task/ship card approved then another part"
                | "edit_task/ship card on a proposed parent"
                | "edit_task/ship card on a hold parent"
        )
}

fn differences(
    case: &str,
    step: usize,
    path: &str,
    old: Option<&Value>,
    new: Option<&Value>,
    out: &mut Vec<Diff>,
) {
    if timing_accident(case, step, path, old, new) {
        return;
    }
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

/// Prepares one worker's schema (migrated, seeded or empty, dirty-tracked) and
/// resets only the tables each write case actually touched (plus any FK
/// dependents) from `seed_schema`.
struct Reload {
    restore: HashMap<String, String>,
    dependents: HashMap<String, Vec<String>>,
}

impl Reload {
    fn setup(
        db: &mut postgres::Client,
        schema: &str,
        seed_schema: &str,
        demo: &Demo,
        empty: bool,
    ) -> Self {
        let migrations = crate_dir().join("../../framework/db/drizzle");
        db.batch_execute(&format!(
            "CREATE SCHEMA {schema}; CREATE SCHEMA {seed_schema}; SET search_path TO {schema}"
        ))
        .unwrap();
        migrate(db, Store::SharedWorkspace, &migrations).unwrap();
        let mut restore = HashMap::new();
        if empty {
            // As the host starts an empty workspace.
            db.execute(
                "INSERT INTO users(id,name,kind,role,status,created_at) VALUES('system:propagation','HyperIdle','ai','system','active',to_char(clock_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'))",
                &[],
            )
            .unwrap();
            restore.insert(
                "users".to_owned(),
                format!("INSERT INTO \"users\" SELECT * FROM {seed_schema}.\"users\";"),
            );
        } else {
            load(db, &demo.world, "workspace").unwrap();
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
#[allow(clippy::too_many_arguments)]
fn compare_worker(
    url: &str,
    db_name: &str,
    schema: &str,
    version: &str,
    cases: &[Case],
    queue: &[usize],
    next: &AtomicUsize,
    empty: bool,
) -> Vec<(usize, Vec<(u16, Value)>)> {
    let demo = Demo::new();
    let known = known_ids(&demo.world);
    let seed_schema = format!("seed_{schema}");
    let mut sync_cfg: postgres::Config = url.parse().unwrap();
    sync_cfg.dbname(db_name);
    let mut sync_db = sync_cfg.connect(postgres::NoTls).unwrap();
    let reload = Reload::setup(&mut sync_db, schema, &seed_schema, &demo, empty);
    drop(sync_db);

    let runtime = tokio::runtime::Runtime::new().unwrap();
    let http = Client::default();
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
                base: Some(demo.root.join("installed-plugins")),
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
                let pos = next.fetch_add(1, Ordering::Relaxed);
                let Some(&idx) = queue.get(pos) else { break };
                let case = &cases[idx];
                let started = SystemTime::now();
                let answers = play(&http, &address, &demo.root, case).await;
                results.push((idx, smoothed(&demo, &known, started, answers)));
                reload.reset_if_dirty(&mut *db.write().await).await;
                if case
                    .steps
                    .iter()
                    .any(|s| s["action"] == "edit_plugin" || s["shell"].is_string())
                {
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
    let home = hyperidle_domain::temp::TempDir::with_prefix("/tmp", "hihome.").unwrap();
    // Git run by the server must not read this computer's own settings.
    // SAFETY: before any worker thread is spawned.
    unsafe {
        env::set_var("HOME", home.path());
        env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
        // Refusals name the folder a plugin was unpacked into.
        env::set_var("TMPDIR", "/tmp");
    }

    let cases = cases();
    let (empty_queue, seeded_queue): (Vec<usize>, Vec<usize>) =
        (0..cases.len()).partition(|&i| cases[i].empty);
    let workers = COMPARE_WORKERS.min(seeded_queue.len());
    let db_name = format!("parity_compare_{}", std::process::id());
    let mut admin = postgres::Client::connect(&url, postgres::NoTls).unwrap();
    admin
        .batch_execute(&format!("CREATE DATABASE {db_name}"))
        .unwrap();

    let version = fs::read_to_string(crate_dir().join("recorded/version")).unwrap();
    let next_seeded = AtomicUsize::new(0);
    let next_empty = AtomicUsize::new(0);
    let mut answers: Vec<_> = std::thread::scope(|scope| {
        let (url, db_name, version, cases) = (&url, &db_name, &version, &cases);
        let (seeded_queue, next_seeded) = (&seeded_queue, &next_seeded);
        let (empty_queue, next_empty) = (&empty_queue, &next_empty);
        let mut handles: Vec<_> = (0..workers)
            .map(|w| {
                scope.spawn(move || {
                    compare_worker(
                        url,
                        db_name,
                        &format!("w{w}"),
                        version,
                        cases,
                        seeded_queue,
                        next_seeded,
                        false,
                    )
                })
            })
            .collect();
        if !empty_queue.is_empty() {
            handles.push(scope.spawn(move || {
                compare_worker(
                    url,
                    db_name,
                    "w_empty",
                    version,
                    cases,
                    empty_queue,
                    next_empty,
                    true,
                )
            }));
        }
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect()
    });
    answers.sort_by_key(|(idx, _)| *idx);
    drop(home);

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
        for (step, (old, (status, mut body))) in old.iter().zip(got).enumerate() {
            let status = json!(status);
            let mut old = old.clone();
            by_id(&case.steps[step], &mut old["body"]);
            by_id(&case.steps[step], &mut body);
            rewritten_parts(&case.steps[..=step], &mut old["body"]);
            rewritten_parts(&case.steps[..=step], &mut body);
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
