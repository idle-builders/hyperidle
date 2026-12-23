use hyperidle_storage::Store;
use postgres::{Client, NoTls};
use std::path::Path;

use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT_DB_ID: AtomicUsize = AtomicUsize::new(0);

pub struct Databases {
    pub admin: Client,
    pub names: Vec<String>,
}
impl Drop for Databases {
    fn drop(&mut self) {
        for db in &self.names {
            let _ = self
                .admin
                .batch_execute(&format!("DROP DATABASE {db} WITH (FORCE)"));
        }
    }
}
impl Databases {
    pub fn prepare(&mut self, url: &str, name: &str, store: Store, folder: &str) -> String {
        let seq = NEXT_DB_ID.fetch_add(1, Ordering::Relaxed);
        let db = format!("replay_{name}_{}_{seq}", std::process::id());
        self.admin
            .batch_execute(&format!("CREATE DATABASE {db}"))
            .unwrap();
        self.names.push(db.clone());
        let cfg = format!("{url} dbname={db}");
        hyperidle_storage::migrate(
            &mut Client::connect(&cfg, NoTls).unwrap(),
            store,
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../framework")
                .join(folder)
                .join("drizzle"),
        )
        .unwrap();
        cfg
    }
}
