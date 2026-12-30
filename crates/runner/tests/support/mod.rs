#[allow(dead_code)]
pub mod stand_in;

use hyperidle_http::{Blocking, ClientRequest, Config};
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

/// One action over HTTP, which must be answered 200; the words of the answer.
#[allow(dead_code)] // Not every program that shares these sends an action.
pub fn post(url: String, key: &str, body: &serde_json::Value) -> String {
    let request = ClientRequest::post(url).header("X-API-Key", key).json(body);
    let reply = Blocking::new(Config::default())
        .send(&request, 16 << 20)
        .unwrap();
    let words = String::from_utf8(reply.body).unwrap();
    assert_eq!(reply.status, 200, "{words}");
    words
}
