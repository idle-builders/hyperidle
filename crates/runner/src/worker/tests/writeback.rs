//! What the old `file-watcher` and `writeback-processor` tests proved, and what they left out.
use super::*;
use crate::{
    actions::Actions,
    tests::stand_in::{reply, stand_in},
    worker::writeback::Files,
};
use serde_json::Value;
use std::{
    collections::VecDeque,
    fs,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

#[derive(Default)]
struct Server {
    calls: Vec<Value>,
    /// Answers given in place of the usual ones, oldest first.
    next: VecDeque<(u16, Value)>,
    made: usize,
}

fn refused(code: &str) -> (u16, Value) {
    let problems = json!([{"code":code,"message":code}]);
    (422, json!({"ok":false,"problems":problems}))
}

/// A working folder against a server that only writes down what it is sent.
struct Rig {
    dir: hyperidle_domain::temp::TempDir,
    db: Arc<hyperidle_pg::Client>,
    actions: Actions,
    server: Arc<Mutex<Server>>,
}

impl Rig {
    async fn new() -> Self {
        let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
        let (db, driver) = hyperidle_pg::connect(&url).await.unwrap();
        tokio::spawn(driver);
        db.batch_execute(
            "CREATE TEMP TABLE agent_runner_keys(agent_id text,agent_key text,moved_away integer);
             INSERT INTO agent_runner_keys VALUES('bot','key',0);
             CREATE TEMP TABLE sessions(id text,notes text);
             INSERT INTO sessions VALUES('s',NULL);",
        )
        .await
        .unwrap();
        let server = Arc::new(Mutex::new(Server::default()));
        let held = server.clone();
        let (addr, _) = stand_in(move |asked| {
            let name = asked.path.strip_prefix("/api/actions/").unwrap().to_owned();
            let input = asked.json();
            let mut server = held.lock().unwrap();
            server.calls.push(input.clone());
            let (status, answer) = server.next.pop_front().unwrap_or_else(|| {
                let data = if name == "search_documents" {
                    json!([{"id":input["ids"][0],"version":7,"scopeKind":"team","scopeId":"t"}])
                } else {
                    let id = input["id"].as_str().map(str::to_owned).unwrap_or_else(|| {
                        server.made += 1;
                        format!("new{}", server.made)
                    });
                    json!({"document":{
                        "id":id,
                        "version":input["version"].as_i64().unwrap_or(0) + 1,
                        "scopeKind":input["scopeKind"].as_str().unwrap_or("team"),
                        "scopeId":"t",
                    }})
                };
                (200, json!({"ok":true,"data":data}))
            });
            async move { reply(status, &answer) }
        })
        .await;
        let db = Arc::new(db);
        let actions = Actions::new(db.clone(), addr, "bot", "s", Some("t1"), None);
        let dir = hyperidle_domain::temp::TempDir::new().unwrap();
        for folder in ["knowledge/rules", "knowledge/people", "work", ".fabric"] {
            fs::create_dir_all(dir.path().join(folder)).unwrap();
        }
        Self {
            dir,
            db,
            actions,
            server,
        }
    }

    fn path(&self, path: &str) -> PathBuf {
        self.dir.path().join(path)
    }

    fn write(&self, path: &str, body: &str) {
        let path = self.path(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
        // Files are taken in the order of writing, and Linux counts their times in steps of up to 10 ms.
        std::thread::sleep(Duration::from_millis(11));
    }

    fn rename(&self, from: &str, to: &str) {
        fs::rename(self.path(from), self.path(to)).unwrap();
    }

    /// The folder as a run finds it, with these documents in its manifest at version 1. A path
    /// ending in `/` is a document that is a folder.
    fn files(&self, docs: &[(&str, &str)], parent: Option<Value>) -> Files {
        let mut items = serde_json::Map::new();
        for (id, path) in docs {
            match path.strip_suffix('/') {
                Some(folder) => self.write(&format!("{folder}/index.md"), "# Folder\n"),
                None => self.write(path, "start"),
            }
            items.insert(
                (*id).into(),
                json!({"version":1,"source_path":path.trim_end_matches('/'),
                       "preserveParent":path.starts_with("knowledge/people/")}),
            );
        }
        self.write(".fabric/manifest.json", &json!({"items":items}).to_string());
        Files::open(self.dir.path(), parent).unwrap()
    }

    async fn save(&self, files: &mut Files) -> Vec<Value> {
        files.save(&self.actions, &self.db, "s").await;
        self.sent()
    }

    fn sent(&self) -> Vec<Value> {
        std::mem::take(&mut self.server.lock().unwrap().calls)
    }

    fn answer(&self, reply: (u16, Value)) {
        self.server.lock().unwrap().next.push_back(reply);
    }

    async fn notes(&self) -> Option<String> {
        self.db
            .query_one("SELECT notes FROM sessions", &[])
            .await
            .unwrap()
            .get(0)
    }
}

fn edit(id: &str, version: i64, body: &str) -> Value {
    json!({"id":id,"version":version,"body":body})
}

fn new_doc(title: &str, format: &str, body: &str) -> Value {
    json!({"title":title,"body":body,"format":format,"status":"proposed","as":"document"})
}

fn under(mut new: Value, id: &str) -> Value {
    new["scopeKind"] = "team".into();
    new["scopeId"] = "t".into();
    new["parent"] = json!({"kind":"document","id":id});
    new
}

fn task() -> Option<Value> {
    Some(json!({"kind":"task","id":"t1"}))
}

fn of_task(mut new: Value) -> Value {
    new["parent"] = task().unwrap();
    new
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn an_edit_is_saved_with_its_version_and_the_next_one_with_the_new() {
    let rig = Rig::new().await;
    let mut files = rig.files(
        &[("one", "knowledge/note.md"), ("two", "knowledge/b.md")],
        None,
    );
    assert_eq!(
        rig.save(&mut files).await,
        [] as [Value; 0],
        "nothing changed"
    );

    rig.write("knowledge/note.md", "revised");
    assert_eq!(rig.save(&mut files).await, [edit("one", 1, "revised")]);
    rig.write("knowledge/note.md", "again");
    assert_eq!(rig.save(&mut files).await, [edit("one", 2, "again")]);

    // The same text written again changes nothing.
    rig.write("knowledge/note.md", "again");
    assert_eq!(rig.save(&mut files).await, [] as [Value; 0]);

    // Removing and rewriting between two looks updates the same tracked document.
    fs::remove_file(rig.path("knowledge/note.md")).unwrap();
    rig.write("knowledge/note.md", "reborn");
    assert_eq!(rig.save(&mut files).await, [edit("one", 3, "reborn")]);
}

/// The document as `search_documents` gives it.
fn row(version: i64, body: &str) -> (u16, Value) {
    let data = json!([{"id":"one","version":version,"body":body}]);
    (200, json!({"ok":true,"data":data}))
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn what_a_person_wrote_meanwhile_stays_beside_what_the_agent_writes() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    rig.answer(refused("stale"));
    rig.answer(row(7, "person\nstart"));
    rig.write("knowledge/note.md", "start\nagent");
    assert_eq!(
        rig.save(&mut files).await,
        [
            edit("one", 1, "start\nagent"),
            json!({"ids":["one"]}),
            edit("one", 7, "person\nstart\nagent"),
        ]
    );
    // The file still lacks the person's line: the next save must not take it away.
    rig.write("knowledge/note.md", "start\nagent\nmore");
    assert_eq!(
        rig.save(&mut files).await,
        [edit("one", 8, "person\nstart\nagent\nmore")]
    );
    rig.write("knowledge/note.md", "start");
    assert_eq!(
        rig.save(&mut files).await,
        [edit("one", 9, "person\nstart")]
    );
    rig.write("knowledge/note.md", "");
    assert_eq!(rig.save(&mut files).await, [edit("one", 10, "person\n")]);
}

/// An agent writes a table without spaces; that changes no cell.
#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_table_written_compactly_keeps_the_cell_a_person_changed() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    let base = "| Name | Status |\n| --- | --- |\n| Alice | Pending |";
    rig.write("knowledge/note.md", base);
    assert_eq!(rig.save(&mut files).await, [edit("one", 1, base)]);
    rig.answer(refused("stale"));
    rig.answer(row(7, &base.replace("Pending", "Done")));
    let agent = "|Name|Status|Cost|\n|-|-|-|\n|Alice|Pending|42|";
    rig.write("knowledge/note.md", agent);
    assert_eq!(
        rig.save(&mut files).await,
        [
            edit("one", 2, agent),
            json!({"ids":["one"]}),
            edit("one", 7, "|Name|Status|Cost|\n|-|-|-|\n| Alice | Done |42|"),
        ]
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn the_last_save_survives_five_collisions_without_another_file_write() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    for version in 2..7 {
        rig.answer(refused("stale"));
        rig.answer(row(version, "person\nstart"));
    }
    rig.write("knowledge/note.md", "start\nagent");
    let ended = CancellationToken::new();
    ended.cancel();
    files.follow(&rig.actions, &rig.db, "s", &ended).await;
    let sent = rig.sent();
    assert_eq!(sent.last(), Some(&edit("one", 6, "person\nstart\nagent")));
    assert_eq!(sent.len(), 11);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_sixth_collision_ends_the_batch() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    for version in 2..7 {
        rig.answer(refused("stale"));
        rig.answer(row(version, "person\nstart"));
    }
    rig.answer(refused("stale"));
    rig.write("knowledge/note.md", "start\nagent");
    assert_eq!(rig.save(&mut files).await.len(), 11);
    assert_eq!(rig.save(&mut files).await, [] as [Value; 0]);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_stripped_title_does_not_change_the_next_insertion() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    rig.answer((
        200,
        json!({"ok":true,"data":{"document":{"version":2,"body":"start"}}}),
    ));
    rig.write("knowledge/note.md", "# Note\n\nstart");
    rig.save(&mut files).await;
    rig.write("knowledge/note.md", "# Note\n\nintro\nstart");
    assert_eq!(rig.save(&mut files).await, [edit("one", 2, "intro\nstart")]);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_stale_save_of_an_app_page_is_dropped_and_the_next_one_goes_through() {
    let rig = Rig::new().await;
    // A title with an extension supplies the filename even for an HTML document.
    rig.write("knowledge/page.md", "start");
    let page = json!({"version":1,"source_path":"knowledge/page.md","format":"html"});
    rig.write(
        ".fabric/manifest.json",
        &json!({"items":{"one":page}}).to_string(),
    );
    let mut files = Files::open(rig.dir.path(), None).unwrap();
    rig.answer(refused("stale"));
    rig.write("knowledge/page.md", "competing");
    assert_eq!(
        rig.save(&mut files).await,
        [edit("one", 1, "competing"), json!({"ids":["one"]})]
    );
    assert_eq!(
        rig.save(&mut files).await,
        [] as [Value; 0],
        "not sent again"
    );
    rig.write("knowledge/page.md", "later");
    assert_eq!(rig.save(&mut files).await, [edit("one", 7, "later")]);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_removed_file_is_only_forgotten() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/Note_abcd1234.md")], task());
    fs::remove_file(rig.path("knowledge/Note_abcd1234.md")).unwrap();
    assert_eq!(rig.save(&mut files).await, [] as [Value; 0]);
    rig.write("knowledge/Note_abcd1234.md", "back");
    assert_eq!(
        rig.save(&mut files).await,
        [of_task(new_doc("Note abcd1234", "markdown", "back"))]
    );
    fs::remove_file(rig.path("knowledge/Note_abcd1234.md")).unwrap();
    rig.save(&mut files).await;
    rig.write("knowledge/Note_abcd1234.md", "third");
    assert_eq!(
        rig.save(&mut files).await,
        [of_task(new_doc("Note abcd1234", "markdown", "third"))]
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_new_file_is_a_proposed_document_of_the_runs_work() {
    let thread = Some(json!({"kind":"thread","id":"th"}));
    for parent in [task(), thread, None] {
        let rig = Rig::new().await;
        let mut files = rig.files(&[], parent.clone());
        for (name, body) in [
            ("trial-price.html", "<p>"),
            ("my_notes.md", "n"),
            ("data.csv", "a,b"),
            (".draft.md", "d"),
            ("plain", "p"),
        ] {
            rig.write(&format!("knowledge/{name}"), body);
        }
        let expected = [
            new_doc("trial price", "html", "<p>"),
            new_doc("my notes", "markdown", "n"),
            new_doc("data", "markdown", "a,b"),
            new_doc(".draft", "markdown", "d"),
            new_doc("plain", "markdown", "p"),
        ]
        .map(|mut new| {
            if let Some(parent) = &parent {
                new["parent"] = parent.clone();
            }
            new
        });
        assert_eq!(rig.save(&mut files).await, expected);
        rig.write("knowledge/plain", "more");
        assert_eq!(rig.save(&mut files).await, [edit("new5", 1, "more")]);
    }
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn folders_are_documents_and_what_is_in_them_takes_their_scope() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("top", "knowledge/Top/")], task());
    fs::create_dir_all(rig.path("knowledge/a/b")).unwrap();
    rig.write("knowledge/a/b/c.md", "c");
    rig.write("knowledge/a/index.md", "about a");
    rig.write("knowledge/rules/r.md", "r");
    rig.write("knowledge/Top/index.md", "about top");
    assert_eq!(
        rig.save(&mut files).await,
        [
            new_doc("a", "markdown", ""),
            under(new_doc("b", "markdown", ""), "new1"),
            // A folder's scope is read again before anything goes into it.
            json!({"ids":["new2"]}),
            under(new_doc("c", "markdown", "c"), "new2"),
            // As in the old app, a folder's own page becomes a document inside it.
            json!({"ids":["new1"]}),
            under(new_doc("index", "markdown", "about a"), "new1"),
            new_doc("rules", "markdown", ""),
            under(new_doc("r", "markdown", "r"), "new5"),
            json!({"ids":["top"]}),
            under(new_doc("index", "markdown", "about top"), "top"),
        ]
    );
    fs::create_dir_all(rig.path("knowledge/people/empty")).unwrap();
    assert_eq!(
        rig.save(&mut files).await,
        [
            new_doc("people", "markdown", ""),
            under(new_doc("empty", "markdown", ""), "new8"),
        ]
    );

    // An existing folder uses its live scope from search_documents, and an inaccessible one fails.
    let mut files = rig.files(&[("top", "knowledge/Top/")], task());
    rig.answer((
        200,
        json!({"ok":true,"data":[{"id":"top","version":2,"scopeKind":"factory","scopeId":null}]}),
    ));
    rig.write("knowledge/Top/live.md", "scoped");
    assert_eq!(
        rig.save(&mut files).await,
        [
            json!({"ids":["top"]}),
            json!({
                "title":"live","body":"scoped","format":"markdown","status":"proposed","as":"document",
                "scopeKind":"factory","scopeId":null,"parent":{"kind":"document","id":"top"}
            }),
        ]
    );
    rig.answer((200, json!({"ok":true,"data":[]})));
    rig.write("knowledge/Top/blocked.md", "cannot save");
    assert_eq!(rig.save(&mut files).await, [json!({"ids":["top"]})]);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_moved_document_only_moves_unless_it_is_about_a_person() {
    let rig = Rig::new().await;
    let mut files = rig.files(
        &[
            ("top", "knowledge/Top/"),
            ("one", "knowledge/One_aaaaaaaa.md"),
            ("about", "knowledge/people/Ann_bbbbbbbb.md"),
        ],
        task(),
    );
    rig.rename("knowledge/One_aaaaaaaa.md", "knowledge/Top/One_aaaaaaaa.md");
    rig.write("knowledge/Top/One_aaaaaaaa.md", "start\nmoved and changed");
    // The move answers with the text a person has written meanwhile.
    rig.answer((
        200,
        json!({"ok":true,"data":[{"id":"top","scopeKind":"team"}]}),
    ));
    let theirs = json!({"version":2,"body":"person\nstart"});
    rig.answer((200, json!({"ok":true,"data":{"document":theirs}})));
    assert_eq!(
        rig.save(&mut files).await,
        [
            json!({"ids":["top"]}),
            json!({"id":"one","parent":{"kind":"document","id":"top"}}),
        ]
    );
    rig.write("knowledge/Top/One_aaaaaaaa.md", "start\nthen written");
    assert_eq!(
        rig.save(&mut files).await,
        [edit("one", 2, "person\nstart\nthen written")]
    );

    rig.rename("knowledge/Top/One_aaaaaaaa.md", "knowledge/Uno_aaaaaaaa.md");
    assert_eq!(
        rig.save(&mut files).await,
        [json!({"id":"one","parent":null})]
    );

    rig.rename(
        "knowledge/people/Ann_bbbbbbbb.md",
        "knowledge/Top/Ann_bbbbbbbb.md",
    );
    rig.write("knowledge/Top/Ann_bbbbbbbb.md", "about Ann");
    assert_eq!(rig.save(&mut files).await, [edit("about", 1, "about Ann")]);

    // Copying a tracked file while the original stays creates a new document, never moves it.
    fs::copy(
        rig.path("knowledge/Uno_aaaaaaaa.md"),
        rig.path("knowledge/Top/Uno_aaaaaaaa.md"),
    )
    .unwrap();
    assert_eq!(
        rig.save(&mut files).await,
        [
            json!({"ids":["top"]}),
            under(
                new_doc("Uno aaaaaaaa", "markdown", "start\nthen written"),
                "top"
            ),
        ]
    );

    // Moving a file out of a folder replaced by a regular file (ENOTDIR) still moves it.
    let mut files = rig.files(
        &[
            ("dir", "knowledge/OldDir/"),
            ("moved", "knowledge/OldDir/Moved_cccccccc.md"),
        ],
        None,
    );
    rig.rename(
        "knowledge/OldDir/Moved_cccccccc.md",
        "knowledge/Moved_cccccccc.md",
    );
    fs::remove_dir_all(rig.path("knowledge/OldDir")).unwrap();
    rig.write("knowledge/OldDir", "now a file");
    let sent = rig.save(&mut files).await;
    assert!(
        sent.contains(&json!({"id":"moved","parent":null})),
        "expected move to root on ENOTDIR: {sent:?}"
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_renamed_folder_is_a_new_one_and_leaves_its_documents_until_written() {
    let rig = Rig::new().await;
    let mut files = rig.files(
        &[
            ("old", "knowledge/Old/"),
            ("one", "knowledge/Old/One_aaaaaaaa.md"),
        ],
        None,
    );
    rig.write("knowledge/Old/plain.md", "q");
    rig.save(&mut files).await;
    rig.rename("knowledge/Old", "knowledge/New");
    assert_eq!(rig.save(&mut files).await, [new_doc("New", "markdown", "")]);
    rig.write("knowledge/New/One_aaaaaaaa.md", "written");
    assert_eq!(
        rig.save(&mut files).await,
        [
            json!({"ids":["new2"]}),
            json!({"id":"one","parent":{"kind":"document","id":"new2"}}),
        ]
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn a_save_the_server_refuses_ends_the_batch_and_forgets_it() {
    for refusal in [refused("forbidden"), (503, json!({}))] {
        let rig = Rig::new().await;
        let mut files = rig.files(&[("one", "knowledge/note.md")], None);
        rig.write("knowledge/a.md", "a");
        rig.write("knowledge/note.md", "n");
        rig.write("knowledge/z.md", "z");
        rig.answer((
            200,
            json!({"ok":true,"data":{"document":{"id":"first","version":1}}}),
        ));
        rig.answer(refusal);
        assert_eq!(
            rig.save(&mut files).await,
            [new_doc("a", "markdown", "a"), edit("one", 1, "n")]
        );
        assert_eq!(rig.save(&mut files).await, [] as [Value; 0], "not retried");
        // What the batch made was not kept, so writing it again makes it again.
        rig.write("knowledge/a.md", "a2");
        assert_eq!(rig.save(&mut files).await, [new_doc("a", "markdown", "a2")]);
    }

    // In follow(), a refused batch must not keep recreating the earlier document every half second.
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    rig.answer((
        200,
        json!({"ok":true,"data":{"document":{"id":"first","version":1}}}),
    ));
    rig.answer(refused("forbidden"));
    let ended = CancellationToken::new();
    let driver = async {
        rig.write("knowledge/a.md", "a");
        rig.write("knowledge/note.md", "n");
        let start = Instant::now();
        while rig.server.lock().unwrap().calls.len() < 2 {
            assert!(start.elapsed() < Duration::from_secs(3));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            rig.sent(),
            [new_doc("a", "markdown", "a"), edit("one", 1, "n")]
        );
        // Wait well past two quiet periods without writing: nothing is sent again.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        assert_eq!(rig.sent(), [] as [Value; 0]);
        ended.cancel();
    };
    tokio::join!(driver, files.follow(&rig.actions, &rig.db, "s", &ended));
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn nothing_is_read_through_a_link() {
    let rig = Rig::new().await;
    let mut files = rig.files(
        &[
            ("linked", "knowledge/linked.md"),
            ("hard", "knowledge/hard.md"),
            ("dir", "knowledge/Dir/"),
            ("child", "knowledge/Dir/child.md"),
        ],
        None,
    );
    let outside = hyperidle_domain::temp::TempDir::new().unwrap();
    fs::write(outside.path().join("secret"), "secret").unwrap();
    fs::write(outside.path().join("child.md"), "outside child").unwrap();
    for name in ["knowledge/linked.md", "knowledge/hard.md"] {
        fs::remove_file(rig.path(name)).unwrap();
    }
    symlink(
        outside.path().join("secret"),
        rig.path("knowledge/linked.md"),
    )
    .unwrap();
    fs::hard_link(outside.path().join("secret"), rig.path("knowledge/hard.md")).unwrap();
    fs::remove_dir_all(rig.path("knowledge/Dir")).unwrap();
    symlink(outside.path(), rig.path("knowledge/Dir")).unwrap();
    assert_eq!(rig.save(&mut files).await, [] as [Value; 0]);

    fs::remove_dir_all(rig.path("knowledge")).unwrap();
    fs::remove_dir_all(rig.path("work")).unwrap();
    symlink(outside.path(), rig.path("knowledge")).unwrap();
    symlink(outside.path(), rig.path("work")).unwrap();
    fs::write(outside.path().join("task-notes.md"), "not ours").unwrap();
    assert_eq!(rig.save(&mut files).await, [] as [Value; 0]);
    assert_eq!(rig.notes().await, None);

    // An unreadable folder inside knowledge/ does not stop siblings from saving.
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new().await;
    let mut files = rig.files(&[], None);
    let locked = rig.path("knowledge/locked");
    fs::create_dir_all(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    rig.write("knowledge/sibling.md", "saved");
    let sent = rig.save(&mut files).await;
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(
        sent.contains(&new_doc("sibling", "markdown", "saved")),
        "sibling should save alongside unreadable folder: {sent:?}"
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn notes_follow_the_file_written_last() {
    let rig = Rig::new().await;
    rig.write("work/task-notes.md", "seeded");
    let mut files = rig.files(&[], None);
    rig.save(&mut files).await;
    assert_eq!(rig.notes().await, None, "what was there is not saved");
    for (name, body) in [
        ("task-notes", "T"),
        ("session-notes", "S"),
        ("task-notes", "T2"),
        ("session-notes", " \n"),
    ] {
        rig.write(&format!("work/{name}.md"), body);
        rig.save(&mut files).await;
        assert_eq!(rig.notes().await.as_deref(), Some(body));
    }
    rig.write("work/session-notes.md", "first");
    std::thread::sleep(Duration::from_millis(20));
    rig.write("work/task-notes.md", "second");
    rig.write("work/other.md", "not notes");
    assert_eq!(rig.save(&mut files).await, [] as [Value; 0]);
    assert_eq!(rig.notes().await.as_deref(), Some("second"));
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn without_a_key_nothing_is_saved() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    rig.db
        .execute("UPDATE agent_runner_keys SET moved_away=1", &[])
        .await
        .unwrap();
    rig.write("knowledge/note.md", "new");
    assert_eq!(rig.save(&mut files).await, [] as [Value; 0]);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL"]
async fn saves_half_a_second_after_the_writing_stops_and_once_at_the_end() {
    let rig = Rig::new().await;
    let mut files = rig.files(&[("one", "knowledge/note.md")], None);
    let ended = CancellationToken::new();
    let program = async {
        let at_start = Instant::now();
        // Still writing: nothing goes out.
        while at_start.elapsed() < Duration::from_millis(1500) {
            rig.write("knowledge/note.md", &format!("{:?}", at_start.elapsed()));
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(rig.sent(), [] as [Value; 0]);
        rig.write("knowledge/note.md", "stopped");
        rig.write("work/artifacts.md", "elsewhere");
        let stopped = Instant::now();
        while rig.server.lock().unwrap().calls.is_empty() {
            assert!(stopped.elapsed() < Duration::from_secs(3), "never saved");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let waited = stopped.elapsed();
        assert!(waited >= Duration::from_millis(500), "{waited:?}");
        assert!(waited < Duration::from_millis(1800), "{waited:?}");
        assert_eq!(rig.sent(), [edit("one", 1, "stopped")]);
        rig.write("knowledge/note.md", "last words");
        ended.cancel();
    };
    tokio::join!(program, files.follow(&rig.actions, &rig.db, "s", &ended));
    assert_eq!(rig.sent(), [edit("one", 2, "last words")]);

    rig.write("knowledge/note.md", "after the run");
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!(rig.sent(), [] as [Value; 0]);
}

const DOCS: &str = "INSERT INTO documents(id,scope_kind,scope_id,title,body,format,status,version,slot,updated_by,created_at,updated_at)
    SELECT x,'team','t',x,'original','markdown','active',1,'ordinary','person','2025','2025'
    FROM unnest(ARRAY['edited','racing','quiet']) x;";

fn source(space: &Path, id: &str) -> PathBuf {
    let manifest: Value =
        serde_json::from_slice(&fs::read(space.join(".fabric/manifest.json")).unwrap()).unwrap();
    space.join(manifest["items"][id]["source_path"].as_str().unwrap())
}

fn text(ws: &mut Client, sql: &str) -> String {
    ws.query_opt(sql, &[])
        .unwrap()
        .and_then(|row| row.get::<_, Option<String>>(0))
        .unwrap_or_default()
}

fn body(ws: &mut Client, id: &str) -> String {
    text(ws, &format!("SELECT body FROM documents WHERE id='{id}'"))
}

/// A run that writes, waits to be let on, writes again and ends.
fn writer(
    h: &Harness,
    go: Arc<tokio::sync::Notify>,
    wrote: Option<Arc<tokio::sync::Notify>>,
    stays: bool,
) -> Worker {
    Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let go = go.clone();
            let wrote = wrote.clone();
            async move {
                fs::write(source(&req.space, "edited"), "while running")?;
                fs::write(source(&req.space, "racing"), "my draft")?;
                fs::write(req.space.join("knowledge/fresh.md"), "new one")?;
                fs::write(req.space.join("work/task-notes.md"), "half way")?;
                // The program may rewrite the list it was given.
                fs::write(req.space.join(".fabric/manifest.json"), "{}")?;
                tokio::select! {
                    _ = go.notified() => {}
                    _ = req.cancel.cancelled() => {}
                }
                fs::write(req.space.join("knowledge/fresh.md"), "last words")?;
                if let Some(wrote) = wrote {
                    wrote.notify_one();
                }
                if stays && !req.cancel.is_cancelled() {
                    req.cancel.cancelled().await;
                }
                if req.cancel.is_cancelled() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                Ok(Turn {
                    id: "writer".into(),
                    text: "done".into(),
                    usage: None,
                })
            }
        },
    )
    .unwrap()
}

/// The workspace, its documents and one run waiting to start.
fn queued(name: &str) -> (Harness, Client) {
    let h = Harness::new(name);
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute(DOCS).unwrap();
    ws.batch_execute(
        "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at)
         VALUES('i','bot','task_run','r','task-1','2026')",
    )
    .unwrap();
    (h, ws)
}

/// Starts it and waits until what it wrote first is on the server.
fn written(ws: &mut Client, worker: &mut Worker) {
    worker.tick().unwrap();
    wait_until(Duration::from_secs(10), || {
        body(ws, "edited") == "while running"
            && text(ws, "SELECT body FROM documents WHERE title='fresh'") == "new one"
    });
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn what_it_writes_is_on_the_server_while_it_runs_and_the_rest_before_it_is_reported() {
    let (h, mut ws) = queued("wb_live");
    let go = Arc::new(tokio::sync::Notify::new());
    let mut worker = writer(&h, go.clone(), None, false);
    written(&mut ws, &mut worker);
    let mut local = h.local();
    assert_eq!(text(&mut local, "SELECT state FROM sessions"), "active");
    wait_until(Duration::from_secs(3), || {
        text(&mut local, "SELECT notes FROM sessions") == "half way"
    });
    let parent = "SELECT parent_kind||' '||parent_id FROM documents WHERE title='fresh'";
    assert_eq!(text(&mut ws, parent), "task task-1");

    go.notify_one();
    wait_until(Duration::from_secs(10), || {
        worker.active[0].turn.is_finished()
    });
    // Saved by the run itself, before anything says it ended.
    assert_eq!(
        text(&mut ws, "SELECT body FROM documents WHERE title='fresh'"),
        "last words"
    );
    assert_eq!(text(&mut local, "SELECT state FROM sessions"), "active");
    worker.tick().unwrap();
    assert_eq!(text(&mut local, "SELECT state FROM sessions"), "done");
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn what_someone_else_wrote_meanwhile_stays_beside_the_agents_words() {
    let (h, mut ws) = queued("wb_stale");
    let go = Arc::new(tokio::sync::Notify::new());
    let mut worker = writer(&h, go.clone(), None, false);
    worker.tick().unwrap();
    ws.batch_execute(
        "UPDATE documents SET body=E'original\\n\\nperson edit', version=2 WHERE id='racing'",
    )
    .unwrap();
    wait_until(Duration::from_secs(10), || {
        body(&mut ws, "edited") == "while running"
    });
    go.notify_one();
    wait_until(Duration::from_secs(10), || {
        worker.active[0].turn.is_finished()
    });
    worker.tick().unwrap();
    assert_eq!(body(&mut ws, "racing"), "my draft\n\nperson edit");
    assert_eq!(body(&mut ws, "quiet"), "original");
    assert_eq!(text(&mut h.local(), "SELECT state FROM sessions"), "done");
    assert!(!h.spaces.path().join(".unsaved").exists());
    worker.shutdown().unwrap();
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn what_waits_is_saved_on_stop_and_quit_but_never_without_the_key_or_on_sudden_loss() {
    for end in ["stop", "quit", "moved", "lost"] {
        let (h, mut ws) = queued(&format!("wb_{end}"));
        let go = Arc::new(tokio::sync::Notify::new());
        let wrote = Arc::new(tokio::sync::Notify::new());
        let mut worker = writer(&h, go.clone(), Some(wrote.clone()), true);
        written(&mut ws, &mut worker);
        let written_last = wrote.notified();
        go.notify_one();
        // Wait until the file is written, before the 500 ms quiet period finishes.
        worker.rt().block_on(written_last);
        let mut local = h.local();
        match end {
            "stop" => {
                let session = text(&mut local, "SELECT id FROM sessions");
                support::post(
                    format!("http://{}/api/actions/stop_session", h.addr),
                    "person-key",
                    &json!({"id":session}),
                );
                wait_until(Duration::from_secs(10), || {
                    worker.tick().unwrap();
                    text(&mut local, "SELECT state FROM sessions") == "stopped"
                });
                worker.shutdown().unwrap();
            }
            "quit" => worker.shutdown().unwrap(),
            "moved" => {
                ws.batch_execute(
                    "UPDATE users SET key_hash=encode(sha256('elsewhere'),'hex') WHERE id='bot'",
                )
                .unwrap();
                wait_until(Duration::from_secs(10), || {
                    worker.tick().unwrap();
                    text(&mut local, "SELECT state FROM sessions") == "stopped"
                });
                worker.shutdown().unwrap();
            }
            _ => drop(worker),
        }
        let saved = text(&mut ws, "SELECT body FROM documents WHERE title='fresh'");
        let expected = if matches!(end, "stop" | "quit") {
            "last words"
        } else {
            "new one"
        };
        assert_eq!(saved, expected, "{end}");
    }
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn losing_one_agents_key_stops_only_its_saves_and_quitting_does_not_hang_on_a_stalled_server() {
    // 1. Two agents running together: losing bot's key stops bot's saves, while bot2 keeps saving.
    let h = Harness::new("wb_two_agents");
    h.seed_basic_workspace();
    let mut ws = h.ws();
    ws.batch_execute(
        "INSERT INTO inbox(id,user_id,reason,key,object_id,created_at) VALUES
         ('i1','bot','task_run','r1','task-1','2026'),
         ('i2','bot2','task_run','r2','task-2','2026')",
    )
    .unwrap();
    let bot_go = Arc::new(tokio::sync::Notify::new());
    let bot_wrote = Arc::new(tokio::sync::Notify::new());
    let bot2_go = Arc::new(tokio::sync::Notify::new());
    let (bg, bw, b2g) = (bot_go.clone(), bot_wrote.clone(), bot2_go.clone());
    let mut worker = Worker::open_with(
        &h.local,
        h.addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let (bg, bw, b2g) = (bg.clone(), bw.clone(), b2g.clone());
            async move {
                let is_bot2 = req.space.to_string_lossy().contains("task-2");
                if is_bot2 {
                    fs::write(req.space.join("knowledge/b2.md"), "b2 first")?;
                    b2g.notified().await;
                    fs::write(req.space.join("knowledge/b2.md"), "b2 second")?;
                    Ok(Turn {
                        id: "b2".into(),
                        text: "done".into(),
                        usage: None,
                    })
                } else {
                    fs::write(req.space.join("knowledge/b1.md"), "b1 first")?;
                    tokio::select! {
                        _ = bg.notified() => {}
                        _ = req.cancel.cancelled() => {}
                    }
                    fs::write(req.space.join("knowledge/b1.md"), "b1 after move")?;
                    bw.notify_one();
                    req.cancel.cancelled().await;
                    Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
                }
            }
        },
    )
    .unwrap();
    worker.tick().unwrap();
    wait_until(Duration::from_secs(10), || {
        text(&mut ws, "SELECT body FROM documents WHERE title='b1'") == "b1 first"
            && text(&mut ws, "SELECT body FROM documents WHERE title='b2'") == "b2 first"
    });
    let wrote_b1 = bot_wrote.notified();
    bot_go.notify_one();
    worker.rt().block_on(wrote_b1);
    ws.batch_execute("UPDATE users SET key_hash=encode(sha256('elsewhere'),'hex') WHERE id='bot'")
        .unwrap();
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        text(
            &mut h.local(),
            "SELECT state FROM sessions WHERE agent_id='bot'",
        ) == "stopped"
    });
    bot2_go.notify_one();
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        text(
            &mut h.local(),
            "SELECT state FROM sessions WHERE agent_id='bot2'",
        ) == "done"
    });
    assert_eq!(
        text(&mut ws, "SELECT body FROM documents WHERE title='b1'"),
        "b1 first"
    );
    assert_eq!(
        text(&mut ws, "SELECT body FROM documents WHERE title='b2'"),
        "b2 second"
    );
    worker.shutdown().unwrap();

    // 1b. Replacing one agent's key directly (owner.take) stops its old run's saves even though
    //     the new key in agent_runner_keys is valid and moved_away=0.
    let (h, mut ws) = queued("wb_key_replaced");
    let go = Arc::new(tokio::sync::Notify::new());
    let wrote = Arc::new(tokio::sync::Notify::new());
    let mut worker = writer(&h, go.clone(), Some(wrote.clone()), true);
    written(&mut ws, &mut worker);
    let written_last = wrote.notified();
    go.notify_one();
    worker.rt().block_on(written_last);
    worker.owner.take("bot").unwrap();
    wait_until(Duration::from_secs(10), || {
        worker.tick().unwrap();
        text(&mut h.local(), "SELECT state FROM sessions") == "stopped"
    });
    assert_eq!(
        text(&mut ws, "SELECT body FROM documents WHERE title='fresh'"),
        "new one"
    );
    worker.shutdown().unwrap();

    // 2. Quitting when edit_document hangs finishes in ~QUIT_SAVE_LIMIT, never 30s.
    let h = Harness::new("wb_quit_hang");
    let rt = tokio::runtime::Runtime::new().unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    let hang_release = release.clone();
    let hang_addr = rt.block_on(async {
        let (addr, _) = stand_in(move |asked| {
            let hang = hang_release.clone();
            async move {
                let data = match asked.path.as_str() {
                    "/api/health/auth" => return reply(200, &json!({"userId":"bot"})),
                    "/api/actions/edit_document" => {
                        hang.notified().await;
                        json!({})
                    }
                    "/api/actions/open_user" => {
                        json!({"user":{"id":"person","kind":"human","teams":[]}})
                    }
                    "/api/actions/search_users" | "/api/actions/inbox" => json!([]),
                    "/api/runner/session" => json!({}),
                    _ => return hyperidle_http::Response::new(404),
                };
                reply(200, &json!({"ok":true,"data":data}))
            }
        })
        .await;
        addr
    });
    let mut local = h.local();
    hyperidle_storage::keys::persist_agent_runner_key(
        &mut local,
        "bot",
        "key",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    enqueue(
        &mut local,
        &json!({
            "sourceKind":"task","sourceId":"task-1","taskId":"task-1",
            "defaultAgentId":"bot","streamId":"task:task-1",
            "sourceCorrelation":{"taskId":"task-1"}
        }),
        "hang-1",
        "2026-01-01T00:00:00.000Z",
    )
    .unwrap();
    let started = Arc::new(tokio::sync::Notify::new());
    let started_run = started.clone();
    let mut worker = Worker::open_with(
        &h.local,
        hang_addr,
        "person-key",
        h.spaces.path(),
        move |req: TurnRequest| {
            let started = started_run.clone();
            async move {
                fs::write(req.space.join("knowledge/hang.md"), "waiting")?;
                started.notify_one();
                req.cancel.cancelled().await;
                Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
            }
        },
    )
    .unwrap();
    let ready = started.notified();
    worker.tick().unwrap();
    worker.rt().block_on(ready);
    let begin = Instant::now();
    worker.shutdown().unwrap();
    let elapsed = begin.elapsed();
    release.notify_waiters();
    assert!(
        elapsed < Duration::from_secs(6),
        "shutdown hung on stalled edit_document: {elapsed:?}"
    );
    assert_eq!(text(&mut local, "SELECT state FROM sessions"), "stopped");
}
