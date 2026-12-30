//! Local runner preferences and stable working directories.
use crate::queue::Lease;
use hyperidle_pg::blocking::Client;
use serde_json::Value;
use std::{
    fmt, fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Debug)]
pub enum Error {
    Invalid(String),
    Storage(hyperidle_pg::blocking::Error),
    Io(io::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(msg) => f.write_str(msg),
            Self::Storage(e) => e.fmt(f),
            Self::Io(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for Error {}
impl From<hyperidle_pg::blocking::Error> for Error {
    fn from(e: hyperidle_pg::blocking::Error) -> Self {
        Self::Storage(e)
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
pub struct Space {
    /// The turn's working folder.
    pub path: PathBuf,
    /// The agent's own space, which the working folder sits in.
    pub root: PathBuf,
    /// The program the agent is pinned to, if it is.
    pub harness: Option<String>,
    pub login: String,
    pub model: Option<String>,
    pub model_provider: Option<String>,
    pub model_options: Option<String>,
}

fn component<'a>(id: &'a str, label: &str) -> Result<&'a str> {
    if id.is_empty() {
        return Err(Error::Invalid(format!(
            "deriveWorkingFolder: {label} must not be empty"
        )));
    }
    if matches!(id, "." | "..") {
        return Err(Error::Invalid(format!(
            "deriveWorkingFolder: {label} must not be '.' or '..'"
        )));
    }
    if id.contains(['/', '\\']) {
        return Err(Error::Invalid(format!(
            "deriveWorkingFolder: {label} must not contain path separators"
        )));
    }
    if id.contains('\0') {
        return Err(Error::Invalid(format!(
            "deriveWorkingFolder: {label} must not contain null bytes"
        )));
    }
    Ok(id)
}

fn resume_path(payload: &Value) -> Result<Option<&str>> {
    let bad = || Error::Invalid("Invalid resume sandboxPath".into());
    let resume = match payload.get("resume") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::Object(map)) => map,
        Some(_) => return Err(bad()),
    };
    let path = match resume.get("sandboxPath") {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(s)) if s.is_empty() => return Ok(None),
        Some(Value::String(s)) => s.as_str(),
        Some(_) => return Err(bad()),
    };
    if path.contains('\0') {
        return Err(bad());
    }
    let parsed = Path::new(path);
    if !parsed.is_absolute()
        || parsed
            .components()
            .any(|part| matches!(part, Component::ParentDir))
    {
        return Err(bad());
    }
    Ok(Some(path))
}

fn slug(name: &str, run: bool) -> String {
    let name = if run
        && let Some((program, owner)) = name.split_once(" for ")
        && !program.is_empty()
        && !program.contains(' ')
    {
        format!("Claude for {owner}")
    } else {
        name.to_string()
    };
    let ws = |c: char| c == '\u{feff}' || c.is_whitespace() && c != '\u{85}';
    let clean: String = name
        .trim_matches(ws)
        .chars()
        .filter(|c| !c.is_control() && !"/\\<>:\"|?*".contains(*c))
        .collect();
    let joined = clean
        .split(ws)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let mut left = 64usize;
    let value: String = joined
        .trim_matches('-')
        .chars()
        .take_while(|c| match left.checked_sub(c.len_utf16()) {
            Some(n) => {
                left = n;
                true
            }
            None => false,
        })
        .collect();
    if value.is_empty() {
        "agent".into()
    } else {
        value
    }
}

/// The first six hex digits of the SHA-1 (FIPS 180-4) of `id`. Folders on disk carry them.
fn suffix(id: &str) -> String {
    let mut message = id.as_bytes().to_vec();
    message.push(0x80);
    message.resize((message.len() + 8).next_multiple_of(64) - 8, 0);
    message.extend((id.len() as u64 * 8).to_be_bytes());
    let mut hash: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    for block in message.chunks_exact(64) {
        let mut words = [0u32; 80];
        for (word, bytes) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        }
        for i in 16..80 {
            words[i] = (words[i - 3] ^ words[i - 8] ^ words[i - 14] ^ words[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = hash;
        for (i, word) in words.into_iter().enumerate() {
            let (f, k) = match i {
                0..20 => ((b & c) | (!b & d), 0x5A827999),
                20..40 => (b ^ c ^ d, 0x6ED9EBA1),
                40..60 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let next = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(word);
            (a, b, c, d, e) = (next, a, b.rotate_left(30), c, d);
        }
        for (sum, part) in hash.iter_mut().zip([a, b, c, d, e]) {
            *sum = sum.wrapping_add(part);
        }
    }
    format!("{:06x}", hash[0] >> 8)
}

fn reserve(root: &Path, name: &str, id: &str) -> Result<PathBuf> {
    fs::create_dir_all(root)?;
    let folder = root.join(name);
    match fs::create_dir(&folder) {
        Ok(()) => Ok(folder),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            let path = root.join(format!("{name}-{}", suffix(id)));
            match fs::create_dir(&path) {
                Ok(()) => Ok(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("No free directory for '{name}' under '{}'", root.display()),
                )
                .into()),
                Err(e) => Err(e.into()),
            }
        }
        Err(e) => Err(e.into()),
    }
}

pub fn resolve(db: &mut Client, root: &Path, lease: &Lease) -> Result<Space> {
    let id = component(&lease.agent, "conversationRunId")?;
    let cfg = &lease.payload["agentConfig"];
    let run = cfg["run"] == true;

    let resume = resume_path(&lease.payload)?;
    let mut relative = PathBuf::new();
    if resume.is_none() {
        if let Some(task) = &lease.task {
            relative.push("tasks");
            relative.push(component(task, "taskId")?)
        } else {
            let thread = lease.payload["callingThreadId"].as_str().ok_or_else(|| {
                Error::Invalid(
                    "deriveWorkingFolder: session has no taskId, callingThreadId, or resumeSandboxPath"
                        .into(),
                )
            })?;
            relative.push("conversations");
            relative.push(component(thread, "callingThreadId")?);
            if run || lease.payload["contextBundle"]["kind"] == "thread" {
                relative.push(id)
            }
        }
    }
    prepare(db, root, id, cfg, relative, resume)
}

fn validate_agent<'a>(agent: &'a Value) -> Result<&'a str> {
    let id = component(
        agent["id"]
            .as_str()
            .ok_or_else(|| Error::Invalid("Missing agent id".into()))?,
        "agentId",
    )?;
    if agent["kind"] != "ai" {
        return Err(Error::Invalid("Not an AI agent".into()));
    }
    Ok(id)
}

pub(crate) fn existing_agent_root(
    db: &mut Client,
    root: &Path,
    agent: &Value,
) -> Result<Option<PathBuf>> {
    let id = validate_agent(agent)?;
    let row = db.query_opt(
        "SELECT space_path FROM agent_run_config WHERE agent_user_id=$1",
        &[&id],
    )?;
    let raw_space: Option<String> = row.map(|r| r.try_get(0)).transpose()?.flatten();
    match raw_space.as_deref().filter(|p| !p.is_empty()) {
        // One person's runs share a folder by name, which another of them may have made.
        None if agent["run"] == true => Ok(Some(
            root.join(slug(agent["name"].as_str().unwrap_or("agent"), true)),
        )),
        None => Ok(None),
        Some(path) if path.contains('\0') => Err(Error::Invalid("Invalid agent space path".into())),
        Some(path) => Ok(Some(PathBuf::from(path))),
    }
}

pub(crate) fn agent_root(db: &mut Client, root: &Path, agent: &Value) -> Result<PathBuf> {
    let id = validate_agent(agent)?;
    Ok(prepare(db, root, id, agent, PathBuf::new(), None)?.path)
}

fn prepare(
    db: &mut Client,
    root: &Path,
    id: &str,
    cfg: &Value,
    relative: PathBuf,
    resume: Option<&str>,
) -> Result<Space> {
    if root
        .to_str()
        .is_none_or(|s| s.is_empty() || s.contains('\0'))
    {
        return Err(Error::Invalid("Invalid spaces root".into()));
    }
    let run = cfg["run"] == true;
    let name = cfg["name"].as_str().unwrap_or("agent");
    let mut tx = db.transaction()?;
    tx.execute(
        "INSERT INTO agent_run_config(agent_user_id) VALUES($1) ON CONFLICT DO NOTHING",
        &[&id],
    )?;
    let row = tx.query_one(
        "SELECT harness_type,space_path,login,model_id,model_provider,model_options_json
         FROM agent_run_config WHERE agent_user_id=$1 FOR UPDATE",
        &[&id],
    )?;
    let raw_harness: Option<String> = row.try_get(0)?;
    let raw_space: Option<String> = row.try_get(1)?;
    let login: String = row.try_get(2)?;
    let model: Option<String> = row.try_get(3)?;
    let model_provider: Option<String> = row.try_get(4)?;
    let model_options: Option<String> = row.try_get(5)?;
    let stored_harness = raw_harness.as_deref().filter(|h| !h.is_empty());
    let stored_space = raw_space.as_deref().filter(|p| !p.is_empty());
    let harness = stored_harness.or_else(|| {
        run.then_some(if cfg["program"] == "codex" {
            "codex"
        } else {
            "claude-code"
        })
    });
    let (base, reserved) = match stored_space {
        Some(path) => {
            if path.contains('\0') {
                return Err(Error::Invalid("Invalid agent space path".into()));
            }
            (PathBuf::from(path), None)
        }
        None if run => (root.join(slug(name, true)), None),
        None => {
            let dir = reserve(root, &slug(name, false), id)?;
            (dir.clone(), Some(dir))
        }
    };
    let path = resume
        .map(PathBuf::from)
        .unwrap_or_else(|| base.join(relative));
    let finish = (|| -> Result<()> {
        let base_str = base
            .to_str()
            .ok_or_else(|| Error::Invalid("Invalid agent space path".into()))?;
        fs::create_dir_all(&base)?;
        if path != base {
            fs::create_dir_all(&path)?;
        }
        if raw_harness.as_deref() != harness || raw_space.as_deref() != Some(base_str) {
            tx.execute(
                "UPDATE agent_run_config SET harness_type=$2,space_path=$3 WHERE agent_user_id=$1",
                &[&id, &harness, &base_str],
            )?;
        }
        tx.commit()?;
        Ok(())
    })();
    if let Err(err) = finish {
        if let Some(dir) = reserved {
            let _ = fs::remove_dir_all(dir);
        }
        return Err(err);
    }
    Ok(Space {
        path,
        root: base,
        harness: harness.map(str::to_owned),
        login,
        model,
        model_provider,
        model_options,
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_taken_name_gets_the_same_six_digits_of_the_id_as_ever() {
        // The first three are the digests of FIPS 180's examples.
        for (id, digits) in [
            ("", "da39a3"),
            ("abc", "a9993e"),
            (
                "abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq",
                "84983e",
            ),
            ("two", "ad782e"),
            ("5da661a5-412b-4ce3-b486-d8ca0bfba719", "40db3d"),
        ] {
            assert_eq!(super::suffix(id), digits, "{id}");
        }
        assert_eq!(super::suffix(&"a".repeat(1_000_000)), "34aa97");
    }

    #[test]
    fn a_name_of_dots_stays_dots_as_it_did() {
        for (name, expected) in [(".", "."), ("..", ".."), ("./.", ".."), ("-.-", ".")] {
            assert_eq!(super::slug(name, false), expected, "{name}");
        }
        // Its folder is taken, so it gets the id's suffix like any taken name.
        let root = hyperidle_domain::temp::TempDir::new().unwrap();
        let made = super::reserve(root.path(), "..", "two").unwrap();
        assert_eq!(made, root.path().join("..-ad782e"));
    }
}
