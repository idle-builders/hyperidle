mod support;
use hyperidle_runner::{queue::*, sessions::admit};
use hyperidle_storage::Store;
use postgres::{Client, NoTls};
use serde_json::json;
#[test]
#[ignore = "requires disposable PostgreSQL"]
fn one_active_session_per_agent_and_folder() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "folder", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    for (id, agent, folder, expected) in [
        ("a", "bot", "/root/a", true),
        ("b", "bot", "/root/a", false),
        ("c", "bot", "/root/c", true),
        ("d", "other", "/root/a", true),
    ] {
        enqueue(&mut db,&json!({"sourceKind":"task","sourceId":id,"taskId":id,"streamId":id,"defaultAgentId":agent,"sourceCorrelation":{}}),id,now).unwrap();
        let lease = claim(&mut db, "runner", now, 1000).unwrap().unwrap();
        assert_eq!(lease.stream, id);
        assert_eq!(
            admit(&mut db, &lease, "default", folder, now)
                .unwrap()
                .is_some(),
            expected
        );
    }
    assert_eq!(
        db.query_one(
            "SELECT count(*) FROM sessions WHERE state='active' AND sandbox_snapshot='/root/a'",
            &[]
        )
        .unwrap()
        .get::<_, i64>(0),
        2
    );
    assert_eq!(
        db.query_one("SELECT count(*) FROM pending_session_reports", &[])
            .unwrap()
            .get::<_, i64>(0),
        3
    );
}
