//! PostgreSQL migrations for a single workspace or runner database.
pub mod backup;
pub mod keys;
pub mod reports;
use hyperidle_domain::{
    plugin_manifest,
    sha::{Sha256, hex},
};
use hyperidle_pg::blocking::{Client, Error as PgError, IsolationLevel, Transaction};
use serde_json::Value;
use std::{collections::HashSet, error::Error, fs, path::Path};

/// Runner exit status that tells the host to retire this sign-in instead of restarting.
pub const REVOKED_EXIT: i32 = 77;
/// The runner does not fit the server: starting it again would not help.
pub const OUTDATED_EXIT: i32 = 78;

const MIGRATION_LOCK_NAMESPACE: i32 = 104_729;
/// Every server holds this lock shared, per schema, for as long as it runs. A migration that does
/// more than add takes it alone, so that none runs beside it. No other lock has this number.
pub const SERVER_LOCK_NAMESPACE: i32 = 104_728;

/// Why a database was not opened, where starting again with the same data would not help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Another process has this data directory.
    Held,
    /// A newer HyperIdle applied migrations this one does not know.
    Newer,
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Held => "another process has the database",
            Self::Newer => "database is newer than this application",
        })
    }
}

impl Error for Refused {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Store {
    LocalWorkspace,
    SharedWorkspace,
    Runner,
}

impl Store {
    fn expected_first_tag(self) -> &'static str {
        match self {
            Store::LocalWorkspace | Store::SharedWorkspace => "0000_easy_ted_forrester",
            Store::Runner => "0000_runner_init",
        }
    }
}

struct Journal {
    dialect: String,
    entries: Vec<Entry>,
}

struct Entry {
    when: i64,
    tag: String,
    /// A server built before it can go on reading and writing without noticing.
    adds: bool,
}

struct LoadedMigration {
    when: i64,
    tag: String,
    adds: bool,
    sql: String,
    hash: String,
}

fn read_journal(text: &[u8]) -> Result<Journal, Box<dyn Error>> {
    let journal: Value = serde_json::from_slice(text)?;
    let string = |value: &Value| value.as_str().map(str::to_owned);
    let entry = |value: &Value| {
        Some(Entry {
            when: value["when"].as_i64()?,
            tag: string(&value["tag"])?,
            adds: value["adds"].as_bool().unwrap_or(false),
        })
    };
    let read = || {
        Some(Journal {
            dialect: string(&journal["dialect"])?,
            entries: journal["entries"]
                .as_array()?
                .iter()
                .map(entry)
                .collect::<Option<_>>()?,
        })
    };
    read().ok_or_else(|| "a field of the migration journal is missing or wrong".into())
}

fn load_migrations(store: Store, folder: &Path) -> Result<Vec<LoadedMigration>, Box<dyn Error>> {
    let journal = read_journal(&fs::read(folder.join("meta/_journal.json"))?)?;
    if journal.dialect != "postgresql" {
        return Err(format!(
            "expected postgresql migration journal, got {}",
            journal.dialect
        )
        .into());
    }
    if journal.entries.is_empty() || journal.entries.windows(2).any(|w| w[0].when >= w[1].when) {
        return Err("expected a nonempty, strictly ordered migration journal".into());
    }
    let expected_first = store.expected_first_tag();
    if journal.entries[0].tag != expected_first {
        return Err(format!(
            "migration journal starts with {}, expected {expected_first} for {store:?}",
            journal.entries[0].tag
        )
        .into());
    }

    let mut seen_tags = HashSet::with_capacity(journal.entries.len());
    let mut migrations = Vec::with_capacity(journal.entries.len());
    for entry in journal.entries {
        if entry.tag.is_empty()
            || !entry
                .tag
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(format!("invalid migration tag: {}", entry.tag).into());
        }
        if !seen_tags.insert(entry.tag.clone()) {
            return Err(format!("duplicate migration tag: {}", entry.tag).into());
        }
        let sql = fs::read_to_string(folder.join(format!("{}.sql", entry.tag)))?;
        let hash = hex(Sha256::digest(sql.as_bytes()));
        migrations.push(LoadedMigration {
            when: entry.when,
            tag: entry.tag,
            adds: entry.adds,
            sql,
            hash,
        });
    }
    Ok(migrations)
}

/// The last workspace migration this build knows.
pub fn last_workspace_migration() -> Option<i64> {
    let journal = include_bytes!("../../../framework/db/drizzle/meta/_journal.json");
    Some(read_journal(journal).ok()?.entries.last()?.when)
}

/// Apply the ordered journal atomically. The caller supplies a dedicated connection
/// with the tenant search path already set for a shared workspace.
pub fn migrate(client: &mut Client, store: Store, folder: &Path) -> Result<usize, Box<dyn Error>> {
    let migrations = load_migrations(store, folder)?;
    let mut tx = client
        .build_transaction()
        .isolation_level(IsolationLevel::ReadCommitted)
        .start()?;
    let schema_row = tx.query_one(
        "SELECT current_schema(), quote_ident(current_schema())",
        &[],
    )?;
    let raw_schema: Option<String> = schema_row.try_get(0)?;
    let quoted_schema: Option<String> = schema_row.try_get(1)?;
    let (raw_schema, quoted_schema) = match (raw_schema, quoted_schema) {
        (Some(raw), Some(quoted)) => (raw, quoted),
        _ => return Err("no active schema on search_path".into()),
    };
    let lock_scope = match store {
        Store::SharedWorkspace => {
            if raw_schema == "drizzle"
                || raw_schema == "information_schema"
                || raw_schema.starts_with("pg_")
            {
                return Err(format!("invalid shared workspace schema: {raw_schema}").into());
            }
            raw_schema.as_str()
        }
        Store::LocalWorkspace | Store::Runner => {
            if raw_schema != "public" {
                return Err(format!(
                    "{store:?} requires current_schema() = public, got {raw_schema}"
                )
                .into());
            }
            "public"
        }
    };
    // Serialize even the first CREATE SCHEMA / CREATE TABLE per database + target schema.
    tx.query_one(
        "SELECT pg_advisory_xact_lock($1, hashtext($2))",
        &[&MIGRATION_LOCK_NAMESPACE, &lock_scope],
    )?;
    // Keep unqualified references (including DROP IF EXISTS) inside this store.
    tx.query_one(
        "SELECT set_config('search_path', $1, true)",
        &[&quoted_schema],
    )?;
    let history_schema = match store {
        Store::SharedWorkspace => quoted_schema.clone(),
        Store::LocalWorkspace | Store::Runner => {
            // Read the committed catalog in a fresh statement after the lock wait.
            // Querying pg_namespace acquires AccessShareLock, flushing stale negative
            // syscache entries if a concurrent first boot just created drizzle.
            if tx
                .query_opt(
                    "SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname = 'drizzle'",
                    &[],
                )?
                .is_none()
            {
                tx.batch_execute("CREATE SCHEMA IF NOT EXISTS drizzle")?;
            }
            "drizzle".into()
        }
    };
    let history = format!("{history_schema}.__drizzle_migrations");
    tx.batch_execute(&format!(
        "CREATE TABLE IF NOT EXISTS {history} (id serial PRIMARY KEY, hash text NOT NULL, created_at bigint, adds boolean NOT NULL DEFAULT false)"
    ))?;
    let applied = tx.query(
        &format!(
            "SELECT created_at, hash, to_jsonb(h)->>'adds' IS NOT DISTINCT FROM 'true'
         FROM {history} h ORDER BY id"
        ),
        &[],
    )?;
    for (entry, row) in migrations.iter().zip(applied.iter()) {
        if row.try_get::<_, Option<i64>>(0)? != Some(entry.when)
            || row.try_get::<_, &str>(1)? != entry.hash
        {
            return Err(format!("migration history differs at {}", entry.tag).into());
        }
    }
    if applied.len() > migrations.len() {
        // An older image still fits a shared workspace whose newer migrations only add.
        let newer = &applied[migrations.len()..];
        if store == Store::SharedWorkspace && newer.iter().all(|row| row.get(2)) {
            return Ok(0);
        }
        return Err(Refused::Newer.into());
    }
    let pending = &migrations[applied.len()..];
    if store != Store::Runner && !applied.is_empty() && pending.iter().any(|m| !m.adds) {
        // A server that was told to stop has 20 seconds to do so.
        tx.batch_execute("SET LOCAL lock_timeout='25s'")?;
        tx.query_one(
            "SELECT pg_advisory_xact_lock($1, hashtext($2))",
            &[&SERVER_LOCK_NAMESPACE, &lock_scope],
        )
        .map_err(|e| match e.code().map(|code| code.code()) {
            Some("55P03") => "servers of this workspace still run; stop them first".into(),
            _ => Box::<dyn Error>::from(e),
        })?;
        tx.batch_execute("SET LOCAL lock_timeout TO DEFAULT")?;
    }
    // A starting server takes its advisory lock before reading history. Take ours before
    // ALTER locks out that read, even on the first upgrade from a history without adds.
    if tx
        .query_opt(
            "SELECT 1 FROM pg_attribute WHERE attrelid=to_regclass($1) AND attname='adds'",
            &[&history],
        )?
        .is_none()
    {
        tx.batch_execute(&format!(
            "ALTER TABLE {history} ADD COLUMN adds boolean NOT NULL DEFAULT false"
        ))?;
    }
    for entry in pending {
        // Scope legacy catalog probes and public FKs without altering shipped files or journal hashes.
        let sql = match entry.tag.as_str() {
            "0004_boolean_coerce" | "0019_U2_at_risk_integer" => entry.sql.replace(
                "information_schema.columns WHERE table_name=",
                "information_schema.columns WHERE table_schema=current_schema() AND table_name=",
            ),
            "0018_U1_schema_migration" => entry
                .sql
                .replace("table_schema = 'public'", "table_schema = current_schema()"),
            "0058_AU44_fold_team_members" => entry.sql.replace(
                "WHERE src.relname = 'users'",
                "WHERE src.relnamespace = (SELECT oid FROM pg_catalog.pg_namespace WHERE nspname = current_schema()) AND ref.relnamespace = src.relnamespace AND src.relname = 'users'",
            ),
            "0119_server_sessions" if matches!(store, Store::SharedWorkspace) => entry.sql.replace(
                r#"REFERENCES "public"."#,
                &format!("REFERENCES {quoted_schema}."),
            ),
            _ => entry.sql.clone(),
        };
        for statement in sql.split("--> statement-breakpoint") {
            tx.batch_execute(statement)
                .map_err(|e| format!("migration {} failed: {}", entry.tag, reason(&e)))?;
        }
        // SQL cannot read files; the next migration drops the column that says where they are.
        if entry.tag == "0138_plugin_manifest" {
            read_in_plugins(&mut tx)?;
        }
        tx.execute(
            &format!("INSERT INTO {history} (hash, created_at, adds) VALUES ($1, $2, $3)"),
            &[&entry.hash, &entry.when, &entry.adds],
        )?;
    }
    tx.commit()?;
    Ok(migrations.len() - applied.len())
}

/// Keeps with each install what its folder holds, for `plugins.manifest` and `mcp_servers`.
pub fn read_in_plugins(tx: &mut Transaction<'_>) -> Result<(), PgError> {
    for row in tx.query(
        "SELECT id,install_path FROM plugins WHERE install_path<>''",
        &[],
    )? {
        let folder = Path::new(row.try_get::<_, &str>(1)?);
        // Empty where the files cannot be read: there was a folder, and restore says so.
        let manifest =
            plugin_manifest::parse(folder).map_or_else(|_| String::new(), |m| m.to_string());
        tx.execute(
            "UPDATE plugins SET manifest=$2,mcp_servers=$3 WHERE id=$1",
            &[
                &row.try_get::<_, &str>(0)?,
                &manifest,
                &plugin_manifest::mcp_names(folder),
            ],
        )?;
    }
    Ok(())
}

/// PostgreSQL's code and message, or why it was not reached. Never DETAIL, which can hold rows.
pub fn reason(error: &PgError) -> String {
    match (error.as_db_error(), error.source()) {
        (Some(db), _) => format!("{error}: {} {}", db.code().code(), db.message()),
        (None, Some(cause)) => format!("{error}: {cause}"),
        (None, None) => error.to_string(),
    }
}

#[cfg(unix)]
pub mod cluster;

/// Take ownership of the optional host lifetime pipe before starting the runtime.
/// Standalone services use signals instead.
///
/// # Safety
/// Call once at process entry before opening any other descriptors. When the
/// host sets HYPERIDLE_PARENT_FD it transfers sole ownership of descriptor 3.
pub unsafe fn parent_pipe() -> Result<Option<std::fs::File>, &'static str> {
    use std::os::fd::FromRawFd;
    let Some(fd) = std::env::var_os("HYPERIDLE_PARENT_FD") else {
        return Ok(None);
    };
    let error = "Expected an open HYPERIDLE_PARENT_FD=3 pipe";
    if fd != "3" {
        return Err(error);
    }
    // Check before creating any other descriptors, then keep the pipe out of program children.
    unsafe {
        let mut stat: libc::stat = std::mem::zeroed();
        if libc::fstat(3, &mut stat) != 0
            || !matches!(stat.st_mode & libc::S_IFMT, libc::S_IFSOCK | libc::S_IFIFO)
            || libc::fcntl(3, libc::F_SETFD, libc::FD_CLOEXEC) < 0
        {
            return Err(error);
        }
        Ok(Some(std::fs::File::from_raw_fd(3)))
    }
}

#[cfg(test)]
mod journal_tests {
    use super::read_journal;

    fn read(text: &str) -> Option<(String, Vec<(i64, String)>)> {
        let journal = read_journal(text.as_bytes()).ok()?;
        let entries = journal.entries.into_iter().map(|e| (e.when, e.tag));
        Some((journal.dialect, entries.collect()))
    }

    #[test]
    fn a_journal_is_read_past_what_it_does_not_use() {
        let text = r#"{"version":"7","dialect":"postgresql","x":1,"x":{"when":1,"when":2},
            "entries":[{"idx":0,"when":-5,"tag":"0000_a","breakpoints":true},
                       {"tag":"a\"}{:,[","wh\u0065n":9223372036854775807,"idx":{"tag":1,"tag":2}}],
            "meta":[{"dialect":0,"dialect":1,"entries":[{"tag":1,"tag":2}]}]}"#;
        let entries = vec![(-5, "0000_a".to_owned()), (i64::MAX, "a\"}{:,[".to_owned())];
        assert_eq!(read(text), Some(("postgresql".to_owned(), entries)));
        let empty = r#" { "entries" : [ ] , "dialect" : "" } "#;
        assert_eq!(read(empty), Some((String::new(), vec![])));
    }

    #[test]
    fn a_missing_or_wrong_field_is_refused() {
        let journal = |dialect: &str, entry: &str| format!("{{{dialect},\"entries\":[{entry}]}}");
        let good = (r#""dialect":"postgresql""#, r#"{"when":1,"tag":"a"}"#);
        assert!(read(&journal(good.0, good.1)).is_some());
        for dialect in [r#""x":1"#, r#""dialect":1"#, r#""dialect":null"#] {
            assert_eq!(read(&journal(dialect, good.1)), None, "{dialect}");
        }
        for entry in [
            "1",
            "null",
            "{}",
            r#"{"when":1}"#,
            r#"{"tag":"a"}"#,
            r#"{"when":"1","tag":"a"}"#,
            r#"{"when":1.0,"tag":"a"}"#,
            r#"{"when":1e3,"tag":"a"}"#,
            r#"{"when":9223372036854775808,"tag":"a"}"#,
            r#"{"when":null,"tag":"a"}"#,
            r#"{"when":1,"tag":2}"#,
        ] {
            assert_eq!(read(&journal(good.0, entry)), None, "{entry}");
        }
        for text in [
            "",
            "null",
            "{}",
            r#"{"dialect":"a"}"#,
            r#"{"entries":[]}"#,
            r#"{"dialect":"a","entries":{}}"#,
            r#"{"dialect":"a","entries":null}"#,
            r#"{"dialect":"a","entries":[]} x"#,
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }
}
