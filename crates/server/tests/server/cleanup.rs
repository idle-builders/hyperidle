use crate::support;
#[allow(dead_code)]
use std::sync::Arc;
use time::{Duration, OffsetDateTime, format_description::well_known::Rfc3339};

#[test]
#[ignore = "requires disposable PostgreSQL"]
fn old_rows_are_cleaned_up() {
    support::migrated(exercise);
}

async fn exercise(url: &str, schema: &str) {
    let (db, conn) = url
        .parse::<tokio_postgres::Config>()
        .unwrap()
        .dbname(schema)
        .connect(tokio_postgres::NoTls)
        .await
        .unwrap();
    tokio::spawn(conn);
    let now = OffsetDateTime::parse("2026-07-13T12:00:00Z", &Rfc3339).unwrap();
    let at = |days: i64| {
        (now - Duration::days(days))
            .format(&Rfc3339)
            .unwrap()
            .replace('Z', ".000Z")
    };
    let (old, recent) = (at(31), at(29));
    db.batch_execute(&format!(
        "INSERT INTO users(id,name,kind,role,status,created_at) VALUES('a','A','ai','agent','active','{recent}');
         INSERT INTO teams(id,name,created_at) VALUES('t','Team','{recent}');
         INSERT INTO threads(id,host_kind,host_id,initiator_id,participants,last_active_at,created_at)
           VALUES('th','team','t','a','[]','{recent}','{recent}');
         INSERT INTO tasks(id,thread_id,team_id,title,state,created_at,updated_at)
           VALUES('k','th','t','Task','in_progress','{recent}','{recent}');
         INSERT INTO changes(id,object,object_id,kind,actor,\"after\",at) VALUES('c','user','a','changed','a','{{}}','{old}');
         INSERT INTO inbox(id,key,reason,user_id,change_id,created_at,read_at,seen_at) VALUES
           ('old-read','1','task_run','a','c','{old}','{recent}','{recent}'),
           ('old-unread','2','task_run','a','c','{old}',NULL,'{recent}'),
           ('recent-read','3','task_run','a','c','{recent}','{recent}','{recent}');"
    ))
    .await
    .unwrap();
    // More finished attempts than one batch of the old server held: all of them go.
    for (n, (id, status, updated)) in [
        ("old-completed", "completed", &old),
        ("old-failed", "failed", &old),
        ("old-cancelled", "cancelled", &old),
        ("old-running", "running", &old),
        ("old-requested", "requested", &old),
        ("recent-completed", "completed", &recent),
    ]
    .into_iter()
    .enumerate()
    {
        db.execute(
            "INSERT INTO task_dispatch_attempts(id,task_id,occasion,agent_id,ordinal,status,created_at,updated_at)
             VALUES($1,'k','accepted','a',$2,$3,$4,$4)",
            &[&id, &(n as i32), &status, updated],
        )
        .await
        .unwrap();
    }
    db.execute(
        "INSERT INTO task_dispatch_attempts(id,task_id,occasion,agent_id,ordinal,status,created_at,updated_at)
         SELECT 'many'||n,'k','accepted','a',100+n,'completed',$1,$1 FROM generate_series(1,600) n",
        &[&old],
    )
    .await
    .unwrap();

    let db = Arc::new(tokio::sync::RwLock::new(db));
    let inbox = hyperidle_server::Inbox::new(db.clone());
    let left = async || -> Vec<String> {
        db.read()
            .await
            .query(
                "SELECT id FROM inbox UNION ALL SELECT id FROM task_dispatch_attempts ORDER BY 1",
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| r.get(0))
            .collect()
    };
    // Starting the server cleans nothing: the first sweep is six hours later.
    let (stop, stopped) = tokio::sync::oneshot::channel();
    stop.send(()).unwrap();
    inbox.run_cleanup_until(stopped).await;
    assert_eq!(left().await.len(), 609);

    inbox.clean_up(now).await.unwrap();
    assert_eq!(
        left().await,
        [
            "old-requested",
            "old-running",
            "old-unread",
            "recent-completed",
            "recent-read"
        ]
    );
}
