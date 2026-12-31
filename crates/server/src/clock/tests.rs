use super::{TICK, cadence};
use hyperidle_pg::{Client, Transaction};
use std::time::{Duration, SystemTime};
use tokio::sync::{mpsc, oneshot};

async fn tick(
    db: &mut Client,
    now: SystemTime,
    mut fire: impl AsyncFnMut(&Transaction<'_>, String) -> Result<(), hyperidle_pg::Error>,
) -> Result<usize, ()> {
    super::tick(db, now, async |tx, step| {
        fire(tx, step).await?;
        Ok(Default::default())
    })
    .await
    .map_err(drop)
}

async fn connect() -> Client {
    let (db, conn) = hyperidle_pg::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap())
        .await
        .unwrap();
    tokio::spawn(conn);
    db
}

async fn create_schema(db: &Client) -> String {
    let schema: String = db
        .query_one(
            "select 'clock_'||replace(gen_random_uuid()::text,'-','')",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    db.batch_execute(&format!(
        "create schema {schema}; set search_path={schema};
 create table workflows(id text primary key, paused boolean);
 create table workflow_steps(id text primary key,workflow_id text,schedule text,next_run_at text,updated_at text);
 create table fired(id text);"
    ))
    .await
    .unwrap();
    schema
}

async fn drop_schema(db: &Client, schema: &str) {
    db.batch_execute(&format!("drop schema if exists {schema} cascade"))
        .await
        .unwrap();
}

async fn record(tx: &Transaction<'_>, step: String) -> Result<(), hyperidle_pg::Error> {
    tx.execute("insert into fired values ($1)", &[&step])
        .await?;
    Ok(())
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with schema creation"]
async fn two_clocks_and_restart() {
    let mut a = connect().await;
    let mut b = connect().await;
    let schema = create_schema(&a).await;
    let set = format!("set search_path={schema}");
    a.batch_execute(
        "insert into workflows values('w',false),('p',true);
 insert into workflow_steps values
 ('later','w','* * * * *','2026-01-02T12:04:00.000Z',null),
 ('paused','p','* * * * *','2026-01-01T12:03:00.000Z',null),
 ('event','w',null,null,null),
 ('bad','w','invalid','2026-01-01T00:00:00.000Z',null);",
    )
    .await
    .unwrap();
    b.batch_execute(&set).await.unwrap();

    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1767355400);
    async fn fail(tx: &Transaction<'_>, step: String) -> Result<(), hyperidle_pg::Error> {
        record(tx, step).await?;
        tx.batch_execute("select 1/0").await
    }

    // A failed step has had its run: the claim stays, the callback's writes do not,
    // and another connection sees the row unlocked immediately.
    let err = tick(&mut a, now, fail).await;
    let unlocked_immediately = b
        .query_one(
            "select next_run_at from workflow_steps where id='bad' for update nowait",
            &[],
        )
        .await;
    let fired_after_fail = a.query("select * from fired", &[]).await.unwrap();

    // Two independent clocks racing on the same due steps claim each due step once.
    a.execute(
        "insert into workflow_steps values
         ('missed','w','*/5 * * * *','2026-01-01T00:00:00.000Z',null)",
        &[],
    )
    .await
    .unwrap();
    let (left, right) = tokio::join!(tick(&mut a, now, record), tick(&mut b, now, record));

    // A restarted clock on a new connection does not re-fire already advanced/cleared steps.
    drop(b);
    let mut c = connect().await;
    c.batch_execute(&set).await.unwrap();
    let after_restart = tick(&mut c, now, record).await.unwrap();

    let fired: Vec<String> = a
        .query("select id from fired order by id", &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    let rows: Vec<(String, Option<String>, Option<String>)> = a
        .query(
            "select id, next_run_at, updated_at from workflow_steps order by id",
            &[],
        )
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();

    drop_schema(&a, &schema).await;

    assert!(err.is_err());
    assert_eq!(
        unlocked_immediately
            .expect("the claim must be committed before tick returns")
            .get::<_, Option<String>>(0),
        None
    );
    assert!(fired_after_fail.is_empty());
    assert_eq!(left.unwrap() + right.unwrap(), 1);
    assert_eq!(after_restart, 0);
    assert_eq!(fired, ["missed"]);
    assert_eq!(
        rows,
        vec![
            ("bad".into(), None, Some("2026-01-02T12:03:20.000Z".into()),),
            ("event".into(), None, None),
            (
                "later".into(),
                Some("2026-01-02T12:04:00.000Z".into()),
                None
            ),
            (
                "missed".into(),
                Some("2026-01-02T12:05:00.000Z".into()),
                Some("2026-01-02T12:03:20.000Z".into()),
            ),
            (
                "paused".into(),
                Some("2026-01-01T12:03:00.000Z".into()),
                None,
            ),
        ]
    );
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with schema creation"]
async fn contention_commit_rollback_and_mid_tick_pause() {
    let mut a = connect().await;
    let mut b = connect().await;
    let admin = connect().await;
    let schema = create_schema(&a).await;
    let set = format!("set search_path={schema}");
    b.batch_execute(&set).await.unwrap();
    admin.batch_execute(&set).await.unwrap();

    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1767355400);

    // 1. Deterministic contention where clock A commits while clock B waits on the claim lock.
    a.batch_execute(
        "insert into workflows values('w1',false),('w2',false);
 insert into workflow_steps values
 ('s1','w1','*/5 * * * *','2026-01-01T00:00:00.000Z',null);",
    )
    .await
    .unwrap();

    let (entered_tx, mut entered_rx) = mpsc::channel(1);
    let (release_tx, mut release_rx) = mpsc::channel(1);
    let clock_a = tick(&mut a, now, async |tx, step| {
        entered_tx.send(()).await.unwrap();
        release_rx.recv().await.unwrap();
        record(tx, format!("a:{step}")).await
    });
    let clock_b = async {
        entered_rx.recv().await.unwrap();
        // Start B while A holds the uncommitted claim transaction open.
        let b_fut = tick(&mut b, now, async |tx, step| {
            record(tx, format!("b:{step}")).await
        });
        tokio::pin!(b_fut);
        // Poll B until it blocks on A's row lock, then release A to commit.
        let mut b_done = None;
        tokio::select! {
            res = &mut b_fut => b_done = Some(res),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        assert!(
            b_done.is_none(),
            "second clock must block on active claim tx"
        );
        release_tx.send(()).await.unwrap();
        b_fut.await
    };
    let (res_a, res_b) = tokio::join!(clock_a, clock_b);

    // 2. Clock A's step fails while clock B waits: A keeps the claim, B finds nothing due.
    admin
        .batch_execute(
            "insert into workflow_steps values
 ('s2','w2','*/5 * * * *','2026-01-01T00:00:00.000Z',null);",
        )
        .await
        .unwrap();
    let (entered2_tx, mut entered2_rx) = mpsc::channel(1);
    let (release2_tx, mut release2_rx) = mpsc::channel(1);
    let clock_a2 = tick(&mut a, now, async |tx, step| {
        record(tx, format!("a:{step}")).await?;
        entered2_tx.send(()).await.unwrap();
        release2_rx.recv().await.unwrap();
        tx.batch_execute("select 1/0").await
    });
    let clock_b2 = async {
        entered2_rx.recv().await.unwrap();
        let b_fut = tick(&mut b, now, async |tx, step| {
            record(tx, format!("b:{step}")).await
        });
        tokio::pin!(b_fut);
        tokio::select! {
            _ = &mut b_fut => panic!("second clock must wait for the failing claim tx"),
            _ = tokio::time::sleep(Duration::from_millis(50)) => {}
        }
        release2_tx.send(()).await.unwrap();
        b_fut.await
    };
    let (res_a2, res_b2) = tokio::join!(clock_a2, clock_b2);

    // 3. Pausing a workflow mid-tick prevents later selected steps of that workflow from firing.
    admin
        .batch_execute(
            "insert into workflows values('w3',false);
 insert into workflow_steps values
 ('p1','w3','*/5 * * * *','2026-01-01T00:00:00.000Z',null),
 ('p2','w3','*/5 * * * *','2026-01-01T00:01:00.000Z',null);",
        )
        .await
        .unwrap();
    let paused_res = tick(&mut a, now, async |tx, step| {
        if step == "p1" {
            admin
                .execute("update workflows set paused=true where id='w3'", &[])
                .await
                .unwrap();
        }
        record(tx, step).await
    })
    .await;

    let fired: Vec<String> = admin
        .query("select id from fired order by id", &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    let p2_next: Option<String> = admin
        .query_one("select next_run_at from workflow_steps where id='p2'", &[])
        .await
        .unwrap()
        .get(0);

    drop_schema(&admin, &schema).await;

    assert_eq!(res_a.unwrap(), 1);
    assert_eq!(res_b.unwrap(), 0);
    assert!(res_a2.is_err());
    assert_eq!(res_b2.unwrap(), 0);
    assert_eq!(paused_res.unwrap(), 1);
    assert_eq!(fired, ["a:s1", "p1"]);
    assert_eq!(p2_next.as_deref(), Some("2026-01-01T00:01:00.000Z"));
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with schema creation"]
async fn failing_step_does_not_starve_later_due_steps() {
    let mut a = connect().await;
    let b = connect().await;
    let schema = create_schema(&a).await;
    let set = format!("set search_path={schema}");
    b.batch_execute(&set).await.unwrap();
    a.batch_execute(
        "insert into workflows values('w',false);
 insert into workflow_steps values
 ('a_poison','w','*/5 * * * *','2026-01-01T00:00:00.000Z',null),
 ('b_healthy','w','*/5 * * * *','2026-01-01T00:00:00.000Z',null);",
    )
    .await
    .unwrap();

    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1767355400);
    let res = tick(&mut a, now, async |tx, step| {
        record(tx, step.clone()).await?;
        if step == "a_poison" {
            tx.batch_execute("select 1/0").await
        } else {
            Ok(())
        }
    })
    .await;

    let poison_unlocked = b
        .query_one(
            "select next_run_at from workflow_steps where id='a_poison' for update nowait",
            &[],
        )
        .await;
    let healthy_next: Option<String> = b
        .query_one(
            "select next_run_at from workflow_steps where id='b_healthy'",
            &[],
        )
        .await
        .unwrap()
        .get(0);
    let fired: Vec<String> = b
        .query("select id from fired order by id", &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();

    drop_schema(&a, &schema).await;

    assert!(res.is_err());
    assert_eq!(
        poison_unlocked
            .expect("poison row lock must be released before tick returns")
            .get::<_, Option<String>>(0)
            .as_deref(),
        Some("2026-01-02T12:05:00.000Z")
    );
    assert_eq!(healthy_next.as_deref(), Some("2026-01-02T12:05:00.000Z"));
    assert_eq!(fired, ["b_healthy"]);
}

#[tokio::test(start_paused = true)]
#[ignore = "requires disposable PostgreSQL with schema creation"]
async fn cadence_and_drain() {
    let mut db = connect().await;
    let inspector = connect().await;
    let schema = create_schema(&db).await;
    inspector
        .batch_execute(&format!("set search_path={schema}"))
        .await
        .unwrap();
    db.batch_execute(
        "insert into workflows values('w',false);
 insert into workflow_steps values('s','w','* * * * *','2000-01-01T00:00:00.000Z',null);",
    )
    .await
    .unwrap();

    let (send, stop) = oneshot::channel();
    let (entered, mut received) = mpsc::channel(4);
    let (release, mut gate) = mpsc::channel(4);
    let clock = async {
        cadence(TICK, stop, async || {
            tick(&mut db, SystemTime::now(), async |tx, step| {
                entered.send(()).await.unwrap();
                gate.recv().await.unwrap();
                record(tx, step).await
            })
            .await
            .unwrap();
            true
        })
        .await;
    };
    let control = async {
        // Not before 30s.
        tokio::time::advance(Duration::from_secs(29)).await;
        assert!(received.try_recv().is_err());
        tokio::time::advance(Duration::from_secs(1)).await;
        received.recv().await.unwrap();

        // Hold tick 1 for 75s (crossing 60s and 90s): no overlapping tick starts.
        tokio::time::advance(Duration::from_secs(75)).await;
        assert!(received.try_recv().is_err());
        assert_eq!(
            inspector
                .query("select * from fired", &[])
                .await
                .unwrap()
                .len(),
            0
        );

        // Release tick 1, wait for its commit by updating the locked row, and re-arm 's'.
        release.send(()).await.unwrap();
        inspector
            .execute(
                "update workflow_steps set next_run_at='2000-01-01T00:00:00.000Z' where id='s'",
                &[],
            )
            .await
            .unwrap();
        assert_eq!(
            inspector
                .query("select * from fired", &[])
                .await
                .unwrap()
                .len(),
            1
        );

        // No immediate catch-up burst at t=105s or t=119s; next tick waits for 120s cadence.
        tokio::time::advance(Duration::from_secs(14)).await;
        assert!(received.try_recv().is_err());
        tokio::time::advance(Duration::from_secs(1)).await;
        received.recv().await.unwrap();

        // Signal stop during tick 2: drains in-flight tx without starting tick 3.
        send.send(()).unwrap();
        tokio::time::advance(Duration::from_secs(90)).await;
        assert!(received.try_recv().is_err());
        assert_eq!(
            inspector
                .query("select * from fired", &[])
                .await
                .unwrap()
                .len(),
            1
        );
        release.send(()).await.unwrap();
    };
    tokio::join!(biased; clock, control);

    let fired_count = inspector
        .query("select * from fired", &[])
        .await
        .unwrap()
        .len();
    drop_schema(&inspector, &schema).await;
    assert_eq!(fired_count, 2);
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL with schema creation"]
async fn unpause_and_lost_connection() {
    let mut a = connect().await;
    let admin = connect().await;
    let schema = create_schema(&a).await;
    let set = format!("set search_path={schema}");
    admin.batch_execute(&set).await.unwrap();
    a.batch_execute(
        "insert into workflows values('p',true);
         insert into workflow_steps values('sp','p','*/5 * * * *','2020-01-01T00:00:00.000Z',null);",
    )
    .await
    .unwrap();

    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1767355400);
    // While paused, due step is skipped and keeps its old next_run_at.
    assert_eq!(tick(&mut a, now, record).await.unwrap(), 0);
    // Unpausing causes missed runs while paused to fire once and advance next_run_at.
    admin
        .execute("update workflows set paused=false where id='p'", &[])
        .await
        .unwrap();
    assert_eq!(tick(&mut a, now, record).await.unwrap(), 1);
    assert_eq!(tick(&mut a, now, record).await.unwrap(), 0);

    // Lost database connection mid-step returns an error and commits neither claim nor fire.
    let (mut doomed, conn) = hyperidle_pg::connect(&std::env::var("HYPERIDLE_TEST_PG").unwrap())
        .await
        .unwrap();
    let driver = tokio::spawn(conn);
    doomed.batch_execute(&set).await.unwrap();
    admin
        .execute(
            "update workflow_steps set next_run_at='2020-01-01T00:00:00.000Z' where id='sp'",
            &[],
        )
        .await
        .unwrap();
    let lost = tick(&mut doomed, now, async |tx, step| {
        record(tx, step).await?;
        driver.abort();
        tx.batch_execute("select 1").await
    })
    .await;
    assert!(lost.is_err());
    let (fired_count, next_at): (i64, String) = {
        let r = admin
            .query_one(
                "select (select count(*) from fired), (select next_run_at from workflow_steps where id='sp')",
                &[],
            )
            .await
            .unwrap();
        (r.get(0), r.get(1))
    };
    drop_schema(&admin, &schema).await;
    assert_eq!(fired_count, 1);
    assert_eq!(next_at, "2020-01-01T00:00:00.000Z");
}
