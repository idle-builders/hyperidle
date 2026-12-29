use crate::support;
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
    let mut busy = vec![];
    for (id, agent, folder, expected) in [
        ("a", "bot", "/root/a", true),
        ("b", "bot", "/root/a", false),
        ("c", "bot", "/root/c", true),
        ("d", "other", "/root/a", true),
    ] {
        let request = enqueue(&mut db,&json!({"sourceKind":"task","sourceId":id,"taskId":id,"streamId":id,"defaultAgentId":agent,"sourceCorrelation":{}}),id,now).unwrap();
        // The busy one is passed over for the rest of the pass.
        let lease = claim(&mut db, "runner", now, 1000, &[], &busy)
            .unwrap()
            .unwrap();
        assert_eq!(lease.stream, id);
        let admitted = admit(&mut db, &lease, "default", folder, now)
            .unwrap()
            .is_some();
        assert_eq!(admitted, expected);
        if !admitted {
            busy.push(request);
        }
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
        // Three runs started, and the one that waits said it is queued.
        4
    );
}

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn two_workers_admitting_the_same_working_folder_never_run_together() {
    let url = std::env::var("HYPERIDLE_TEST_PG").unwrap();
    let mut temp = support::Databases {
        admin: Client::connect(&url, NoTls).unwrap(),
        names: vec![],
    };
    let local = temp.prepare(&url, "folder_race", Store::Runner, "runner-db");
    let mut db = Client::connect(&local, NoTls).unwrap();
    let now = "2026-01-01T00:00:00.000Z";
    for i in 0..8 {
        let folder = format!("/root/shared-{i}");
        for k in ["a", "b"] {
            let key = format!("{i}-{k}");
            enqueue(
                &mut db,
                &json!({"sourceKind":"task","sourceId":key,"taskId":key,"streamId":key,"defaultAgentId":"bot","sourceCorrelation":{}}),
                &key,
                now,
            )
            .unwrap();
        }
        let l1 = claim(&mut db, "w1", now, 10_000, &[], &[])
            .unwrap()
            .unwrap();
        let l2 = claim(&mut db, "w2", now, 10_000, &[], &[])
            .unwrap()
            .unwrap();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
        let (r1, r2) = std::thread::scope(|s| {
            let (b1, u1, f1) = (barrier.clone(), local.clone(), folder.clone());
            let t1 = s.spawn(move || {
                let mut c = Client::connect(&u1, NoTls).unwrap();
                b1.wait();
                admit(&mut c, &l1, "default", &f1, now).unwrap()
            });
            let mut c = Client::connect(&local, NoTls).unwrap();
            barrier.wait();
            let second = admit(&mut c, &l2, "default", &folder, now).unwrap();
            (t1.join().unwrap(), second)
        });
        assert_ne!(
            r1.is_some(),
            r2.is_some(),
            "iteration {i}: expected exactly one admit, got ({r1:?}, {r2:?})"
        );
        let active: i64 = db
            .query_one(
                "SELECT count(*) FROM sessions WHERE agent_id='bot' AND sandbox_snapshot=$1 AND state='active'",
                &[&folder],
            )
            .unwrap()
            .get(0);
        assert_eq!(active, 1);
        // Clean up the active session and waiting request for the next iteration.
        db.batch_execute("DELETE FROM sessions; DELETE FROM agent_session_requests;")
            .unwrap();
    }
}
