//! Against a real server, named by `HYPERIDLE_TEST_PG`. Each test makes its own temporary tables.
use hyperidle_pg::{Client, Config, IsolationLevel, SqlState, blocking, connect};
use std::{
    future::Future,
    io::{Read, Write},
    net::{Shutdown, TcpListener, TcpStream},
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    task::{Context, Waker},
    time::{Duration, Instant},
};

fn server() -> String {
    std::env::var("HYPERIDLE_TEST_PG").expect("HYPERIDLE_TEST_PG")
}

async fn open(address: &str) -> Client {
    let (client, connection) = connect(address).await.unwrap();
    tokio::spawn(connection);
    client
}

async fn pid(client: &Client) -> i32 {
    client
        .query_one("SELECT pg_backend_pid()", &[])
        .await
        .unwrap()
        .get(0)
}

/// What the server says the backend is doing: `idle`, `idle in transaction`, …, or gone.
async fn state(watcher: &Client, pid: i32) -> Option<String> {
    watcher
        .query_opt("SELECT state FROM pg_stat_activity WHERE pid=$1", &[&pid])
        .await
        .unwrap()
        .map(|row| row.get(0))
}

async fn until_state(watcher: &Client, pid: i32, wanted: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while state(watcher, pid).await.as_deref() != Some(wanted) {
        assert!(Instant::now() < end, "never {wanted}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn soon<T>(what: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(10), what)
        .await
        .expect("it hangs")
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn every_type_and_its_null_comes_back_unchanged() {
    let db = open(&server()).await;
    let text = "a'b\"c\\d{e},ø\n😀";
    let list = vec![text.to_owned(), String::new(), "NULL".to_owned()];
    let bytes = vec![0_u8, 1, 0xff, b'\\'];
    let row = db
        .query_one(
            "SELECT $1::text, $2::bool, $3::int4, $4::int8, $5::float8, $6::bytea, $7::text[],
                    $8::text[], $9::varchar, ARRAY['x']::varchar[]",
            &[
                &text,
                &true,
                &-7_i32,
                &i64::MIN,
                &1.5_f64,
                &bytes,
                &list,
                &Vec::<String>::new(),
                &String::new(),
            ],
        )
        .await
        .unwrap();
    assert_eq!(row.get::<_, &str>(0), text);
    assert!(row.get::<_, bool>(1));
    assert_eq!(row.get::<_, i32>(2), -7);
    assert_eq!(row.get::<_, i64>(3), i64::MIN);
    assert_eq!(row.get::<_, f64>(4), 1.5);
    assert_eq!(row.get::<_, Vec<u8>>(5), bytes);
    assert_eq!(row.get::<_, Vec<String>>(6), list);
    assert!(row.get::<_, Vec<String>>(7).is_empty());
    assert_eq!(row.get::<_, String>(8), "");
    assert_eq!(row.get::<_, Vec<String>>(9), ["x"]);

    let none = db
        .query_one(
            "SELECT $1::text, $2::bool, $3::int4, $4::int8, $5::float8, $6::bytea, $7::text[]",
            &[
                &None::<&str>,
                &None::<bool>,
                &None::<i32>,
                &None::<i64>,
                &None::<f64>,
                &None::<Vec<u8>>,
                &None::<Vec<String>>,
            ],
        )
        .await
        .unwrap();
    assert_eq!(none.get::<_, Option<&str>>(0), None);
    assert_eq!(none.get::<_, Option<bool>>(1), None);
    assert_eq!(none.get::<_, Option<i32>>(2), None);
    assert_eq!(none.get::<_, Option<i64>>(3), None);
    assert_eq!(none.get::<_, Option<f64>>(4), None);
    assert_eq!(none.get::<_, Option<Vec<u8>>>(5), None);
    assert_eq!(none.get::<_, Option<Vec<String>>>(6), None);
    assert!(none.try_get::<_, &str>(0).is_err());
    assert!(none.try_get::<_, i64>(2).is_err(), "int4 is not i64");
    assert!(row.try_get::<_, &str>("missing").is_err());

    // Types the server infers from where a parameter stands.
    let inferred = db
        .query_one(
            "SELECT ($1::text IS NULL OR $1 = 'x') AS first, $2::text::timestamptz IS NULL",
            &[&None::<&str>, &None::<&str>],
        )
        .await
        .unwrap();
    assert!(inferred.get::<_, bool>("first"));
    db.batch_execute("CREATE TEMP TABLE t(v varchar, n int4, j jsonb, at timestamptz, m numeric)")
        .await
        .unwrap();
    let changed = db
        .execute(
            "INSERT INTO t VALUES($1,$2,$3::text::jsonb,$4::text::timestamptz,$2)",
            &[&"v", &3_i32, &"{\"a\":1}", &"2026-01-02T03:04:05Z"],
        )
        .await
        .unwrap();
    assert_eq!(changed, 1);
    let row = db
        .query_one("SELECT v, n, j::text, m::text FROM t WHERE v=$1", &[&"v"])
        .await
        .unwrap();
    assert_eq!(row.get::<_, &str>("v"), "v");
    assert_eq!(row.get::<_, &str>(2), "{\"a\": 1}");
    assert_eq!(row.get::<_, &str>(3), "3");

    // A NUL is refused by the server, never cut off on the way.
    let error = db
        .query_one("SELECT $1::text", &[&"a\0b"])
        .await
        .err()
        .unwrap();
    assert_eq!(error.code().unwrap().code(), "22021");
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn an_error_says_what_and_leaves_the_connection_usable() {
    let db = open(&server()).await;
    db.batch_execute("CREATE TEMP TABLE u(id int4 CONSTRAINT u_pkey PRIMARY KEY)")
        .await
        .unwrap();
    db.execute("INSERT INTO u VALUES(1)", &[]).await.unwrap();
    let error = db
        .execute("INSERT INTO u VALUES(1)", &[])
        .await
        .unwrap_err();
    let said = error.as_db_error().unwrap();
    assert_eq!(said.code().code(), "23505");
    assert_eq!(said.constraint(), Some("u_pkey"));
    assert_eq!(error.to_string(), "db error");
    assert!(said.detail().unwrap().contains("(1)"));
    let error = db
        .query("SELECT $1::text::timestamptz", &[&"not a date"])
        .await
        .err()
        .unwrap();
    assert_eq!(error.code(), Some(&SqlState::INVALID_DATETIME_FORMAT));
    // A batch is one transaction: what stood before the failing statement is undone.
    let error = db
        .batch_execute("INSERT INTO u VALUES(2); SELECT 1/0; INSERT INTO u VALUES(3)")
        .await
        .unwrap_err();
    assert_eq!(error.code().unwrap().code(), "22012");
    db.batch_execute("").await.unwrap();
    let count: i64 = db
        .query_one("SELECT count(*) FROM u", &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(count, 1);
    assert!(db.query_one("SELECT 1 WHERE false", &[]).await.is_err());
    assert!(
        db.query_opt("SELECT 1 WHERE false", &[])
            .await
            .unwrap()
            .is_none()
    );
    assert!(db.query_opt("VALUES (1),(2)", &[]).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL"]
async fn many_callers_on_one_connection_each_get_their_own_answer() {
    let db = Arc::new(open(&server()).await);
    let callers: Vec<_> = (0..32_i64)
        .map(|caller| {
            let db = db.clone();
            tokio::spawn(async move {
                for round in 0..100_i64 {
                    if round % 10 == 3 && caller % 4 == 0 {
                        // A batch and an error in the middle of the others.
                        db.batch_execute("SELECT 1; SELECT 2").await.unwrap();
                        assert!(db.query("SELECT 1/0", &[]).await.is_err());
                    }
                    let n = caller * 1000 + round;
                    let got: i64 = db.query_one("SELECT $1::int8", &[&n]).await.unwrap().get(0);
                    assert_eq!(got, n);
                }
            })
        })
        .collect();
    soon(async {
        for caller in callers {
            caller.await.unwrap();
        }
    })
    .await;
}

/// Polls a future `polls` times, a millisecond apart, then gives it up.
async fn give_up_after<T>(polls: usize, what: impl Future<Output = T>) -> bool {
    let mut what = pin!(what);
    let mut context = Context::from_waker(Waker::noop());
    for _ in 0..polls {
        if what.as_mut().poll(&mut context).is_ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL"]
async fn a_caller_that_gives_up_at_any_step_leaves_nothing_behind() {
    let watcher = open(&server()).await;
    let mut db = open(&server()).await;
    let backend = pid(&db).await;
    db.batch_execute("CREATE TEMP TABLE g(n int8)")
        .await
        .unwrap();
    for polls in 0..8 {
        give_up_after(polls, db.query("SELECT pg_sleep(0.002)", &[])).await;
        give_up_after(polls, db.batch_execute("SELECT 1; SELECT pg_sleep(0.002)")).await;
        give_up_after(polls, db.transaction()).await;
        give_up_after(polls, async {
            let tx = db.build_transaction().start().await.unwrap();
            tx.execute("INSERT INTO g VALUES(-1)", &[]).await.unwrap();
            tx.query("SELECT pg_sleep(0.002)", &[]).await.unwrap();
            tx.rollback().await.unwrap();
        })
        .await;
        let committed = give_up_after(polls, async {
            let tx = db
                .build_transaction()
                .isolation_level(IsolationLevel::RepeatableRead)
                .start()
                .await
                .unwrap();
            tx.execute("INSERT INTO g VALUES($1)", &[&(polls as i64)])
                .await
                .unwrap();
            tx.commit().await.unwrap();
        })
        .await;
        // The next caller gets its own answer, and no transaction was left open.
        let got: i64 = soon(db.query_one("SELECT $1::int8", &[&(polls as i64)]))
            .await
            .unwrap()
            .get(0);
        assert_eq!(got, polls as i64);
        until_state(&watcher, backend, "idle").await;
        let rows: i64 = db
            .query_one("SELECT count(*) FROM g WHERE n=$1", &[&(polls as i64)])
            .await
            .unwrap()
            .get(0);
        assert!(rows == 1 || (!committed && rows == 0));
        let undone: i64 = db
            .query_one("SELECT count(*) FROM g WHERE n=-1", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(undone, 0);
    }
    // Giving up a connection attempt closes it.
    for polls in 0..4 {
        give_up_after(polls, connect(&server())).await;
    }
    // Dropping the client ends the connection, after what was queued.
    drop(db);
    let end = Instant::now() + Duration::from_secs(10);
    while state(&watcher, backend).await.is_some() {
        assert!(Instant::now() < end, "still connected");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

const PASS: u8 = 0;
/// Nothing gets through, and nothing is said: a network that went away.
const SILENT: u8 = 1;
/// The connection breaks.
const CUT: u8 = 2;
/// The next COMMIT never reaches the server.
const CUT_BEFORE_COMMIT: u8 = 3;
/// The next COMMIT reaches the server, but its answer is lost.
const CUT_AFTER_COMMIT: u8 = 4;

/// A network between us and the server that can be made to fail.
struct Network {
    address: String,
    mode: Arc<AtomicU8>,
    sockets: Arc<Mutex<Vec<TcpStream>>>,
}

impl Network {
    fn new() -> Self {
        let config: Config = server().parse().unwrap();
        let conninfo = server();
        let port = conninfo
            .split_whitespace()
            .find_map(|p| p.strip_prefix("port="))
            .unwrap_or("5432")
            .to_owned();
        let target = match config.get_hosts().first() {
            Some(hyperidle_pg::Host::Tcp(host)) => format!("{host}:{port}"),
            _ => panic!("the test server must listen on TCP"),
        };
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!(
            "{conninfo} host=127.0.0.1 port={}",
            listener.local_addr().unwrap().port()
        );
        let mode = Arc::new(AtomicU8::new(PASS));
        let sockets = Arc::new(Mutex::new(Vec::new()));
        let (m, s) = (mode.clone(), sockets.clone());
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                let upstream = TcpStream::connect(&target).unwrap();
                s.lock().unwrap().push(client.try_clone().unwrap());
                s.lock().unwrap().push(upstream.try_clone().unwrap());
                let lose = Arc::new(AtomicBool::new(false));
                let pumps = [
                    (client.try_clone().unwrap(), upstream.try_clone().unwrap()),
                    (upstream, client),
                ];
                for (down, (mut from, mut to)) in pumps.into_iter().enumerate() {
                    let (mode, lose) = (m.clone(), lose.clone());
                    std::thread::spawn(move || {
                        let mut bytes = vec![0; 65536];
                        while let Ok(n @ 1..) = from.read(&mut bytes) {
                            let now = mode.load(Ordering::SeqCst);
                            let commit =
                                down == 0 && bytes[..n].windows(7).any(|w| w == b"COMMIT\0");
                            if now == CUT_BEFORE_COMMIT && commit {
                                break;
                            }
                            if now == CUT_AFTER_COMMIT && commit {
                                lose.store(true, Ordering::SeqCst);
                            }
                            if down == 1 && lose.load(Ordering::SeqCst) {
                                break;
                            }
                            if now != SILENT && to.write_all(&bytes[..n]).is_err() {
                                break;
                            }
                        }
                        let _ = from.shutdown(Shutdown::Both);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
            }
        });
        Self {
            address,
            mode,
            sockets,
        }
    }

    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
        if mode == CUT {
            for socket in self.sockets.lock().unwrap().drain(..) {
                let _ = socket.shutdown(Shutdown::Both);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL"]
async fn a_cut_in_a_query_is_an_error_and_the_connection_says_it_is_closed() {
    let network = Network::new();
    let (db, connection) = connect(&network.address).await.unwrap();
    let db = Arc::new(db);
    let waiting: Vec<_> = (0..5)
        .map(|i| {
            let db = db.clone();
            tokio::spawn(async move {
                if i == 2 {
                    db.batch_execute("SELECT pg_sleep(30)").await
                } else {
                    db.query("SELECT pg_sleep(30)", &[]).await.map(drop)
                }
            })
        })
        .collect();
    tokio::time::sleep(Duration::from_millis(100)).await;
    network.set(CUT);
    for caller in waiting {
        assert!(soon(caller).await.unwrap().is_err());
        assert!(db.is_closed());
    }
    assert!(soon(connection).await.is_err());
    assert!(soon(db.query("SELECT 1", &[])).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL"]
async fn a_commit_whose_answer_is_lost_is_never_a_success() {
    let watcher = open(&server()).await;
    watcher
        .batch_execute("DROP TABLE IF EXISTS pg_commit_cut; CREATE TABLE pg_commit_cut(n int8)")
        .await
        .unwrap();
    for (cut, stored) in [(CUT_BEFORE_COMMIT, 0_i64), (CUT_AFTER_COMMIT, 1)] {
        let network = Network::new();
        let mut db = open(&network.address).await;
        let backend = pid(&db).await;
        let tx = db.transaction().await.unwrap();
        tx.execute("INSERT INTO pg_commit_cut VALUES($1)", &[&i64::from(cut)])
            .await
            .unwrap();
        network.set(cut);
        assert!(soon(tx.commit()).await.is_err());
        assert!(db.is_closed());
        let end = Instant::now() + Duration::from_secs(10);
        while state(&watcher, backend).await.is_some() {
            assert!(Instant::now() < end);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let rows: i64 = watcher
            .query_one(
                "SELECT count(*) FROM pg_commit_cut WHERE n=$1",
                &[&i64::from(cut)],
            )
            .await
            .unwrap()
            .get(0);
        assert_eq!(rows, stored);
    }
    watcher
        .batch_execute("DROP TABLE pg_commit_cut")
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL"]
async fn a_silent_network_hangs_no_caller_that_gives_up_and_no_drop() {
    let network = Network::new();
    let mut db = open(&network.address).await;
    let tx = db.transaction().await.unwrap();
    network.set(SILENT);
    let started = Instant::now();
    let waited = tokio::time::timeout(Duration::from_millis(200), tx.query("SELECT 1", &[])).await;
    assert!(waited.is_err());
    drop(tx);
    drop(db);
    // The address's own time limit holds too.
    let config: Config = format!("{} connect_timeout=1", network.address)
        .parse()
        .unwrap();
    let error = soon(config.connect()).await.err().unwrap();
    assert_eq!(error.to_string(), "timeout waiting for server");
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs PostgreSQL"]
async fn a_session_the_server_ends_says_why() {
    let watcher = open(&server()).await;
    let (db, connection) = connect(&server()).await.unwrap();
    let backend = pid(&db).await;
    let db = Arc::new(db);
    let running = tokio::spawn({
        let db = db.clone();
        async move { db.query("SELECT pg_sleep(30)", &[]).await.map(drop) }
    });
    until_state(&watcher, backend, "active").await;
    watcher
        .query("SELECT pg_terminate_backend($1)", &[&backend])
        .await
        .unwrap();
    let error = soon(running).await.unwrap().unwrap_err();
    assert_eq!(error.code().unwrap().code(), "57P01");
    assert!(db.is_closed());
    assert!(soon(connection).await.is_err());

    // Aborting the task that holds the connection closes it.
    let (db, connection) = connect(&server()).await.unwrap();
    let driver = tokio::spawn(connection);
    let backend = pid(&db).await;
    driver.abort();
    let _ = driver.await;
    assert!(soon(db.query("SELECT 1", &[])).await.is_err());
    assert!(db.is_closed());
    let end = Instant::now() + Duration::from_secs(10);
    while state(&watcher, backend).await.is_some() {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    // Ended while idle: noticed without being asked.
    let idle = open(&server()).await;
    let backend = pid(&idle).await;
    watcher
        .query("SELECT pg_terminate_backend($1)", &[&backend])
        .await
        .unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !idle.is_closed() {
        assert!(Instant::now() < end);
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(soon(idle.query("SELECT 1", &[])).await.is_err());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_refused_connection_carries_the_server_s_code() {
    let error = connect(&format!("{} dbname=no_such_database", server()))
        .await
        .err()
        .unwrap();
    assert_eq!(error.code().unwrap().code(), "3D000");
    assert!(
        error
            .as_db_error()
            .unwrap()
            .message()
            .contains("no_such_database")
    );
    let error = connect("host=127.0.0.1 port=1 user=x").await.err().unwrap();
    assert!(error.code().is_none());
    assert_eq!(error.to_string(), "error connecting to server");
    assert!(connect("user=x").await.is_err(), "a host is required");
    assert!("host=x nonsense=1".parse::<Config>().is_err());
    assert!("host=x port=notaport".parse::<Config>().is_err());
    // A socket that nothing serves: the cause stays the system's own.
    let error = connect("host=/nowhere user=x").await.err().unwrap();
    let cause = std::error::Error::source(&error)
        .and_then(|cause| cause.downcast_ref::<std::io::Error>())
        .unwrap();
    assert_eq!(cause.kind(), std::io::ErrorKind::NotFound);
}

/// Run again with the variables libpq reads set to nonsense.
#[test]
#[ignore = "needs PostgreSQL"]
fn callers_without_a_runtime() {
    let config: blocking::Config = server().parse().unwrap();
    let mut db = config.connect().unwrap();
    db.batch_execute("CREATE TEMP TABLE b(n int4)").unwrap();
    {
        let mut tx = db.transaction().unwrap();
        tx.execute("INSERT INTO b VALUES(1)", &[]).unwrap();
    }
    let mut tx = db.transaction().unwrap();
    tx.execute("INSERT INTO b VALUES(2)", &[]).unwrap();
    tx.commit().unwrap();
    let rows = db.query("SELECT n FROM b", &[]).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<_, i32>(0), 2);
    assert!(!db.is_closed());
    let _ = db.query("SELECT pg_terminate_backend(pg_backend_pid())", &[]);
    assert!(db.query("SELECT 1", &[]).is_err());
    assert!(db.is_closed());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn commit_reports_an_aborted_transaction() {
    let mut db = open(&server()).await;
    let tx = db.transaction().await.unwrap();
    assert!(tx.execute("SELECT 1/0", &[]).await.is_err());
    assert!(tx.commit().await.is_err());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn too_many_parameters_do_not_disconnect_other_callers() {
    let db = open(&server()).await;
    let params = vec![&1_i32 as &(dyn hyperidle_pg::types::ToSql + Sync); 65536];
    assert!(db.execute("SELECT 1", &params).await.is_err());
    db.query_one("SELECT 1", &[]).await.unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn abort_after_client_drop_still_interrupts_a_silent_socket() {
    let network = Network::new();
    let (db, connection) = connect(&network.address).await.unwrap();
    let backend = pid(&db).await;
    let watcher = open(&server()).await;
    network.set(SILENT);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), db.query("SELECT 1", &[]))
            .await
            .is_err()
    );
    drop(db);
    tokio::time::sleep(Duration::from_millis(100)).await;
    drop(connection);
    let end = Instant::now() + Duration::from_secs(2);
    while state(&watcher, backend).await.is_some() {
        assert!(Instant::now() < end, "still connected");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_custom_column_index_cannot_wrap_to_another_column() {
    struct Wrapped;
    impl std::fmt::Display for Wrapped {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("wrapped")
        }
    }
    impl hyperidle_pg::types::RowIndex for Wrapped {
        fn column(&self, _: &hyperidle_pg::Row) -> Option<usize> {
            Some(1_usize << 32)
        }
    }
    let db = open(&server()).await;
    let row = db.query_one("SELECT 1", &[]).await.unwrap();
    assert!(row.try_get::<_, i32>(Wrapped).is_err());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn large_replies_and_parameters_make_progress_together() {
    let db = open(&server()).await;
    let bytes = vec![7_u8; 8 * 1024 * 1024];
    let (first, second, third) = soon(async {
        tokio::join!(
            db.query_one("SELECT repeat('x', 8388608)", &[]),
            async {
                db.query_one("SELECT octet_length($1::bytea)", &[&bytes])
                    .await
            },
            db.query_one("SELECT 3", &[])
        )
    })
    .await;
    assert_eq!(first.unwrap().get::<_, &str>(0).len(), bytes.len());
    assert_eq!(second.unwrap().get::<_, i32>(0) as usize, bytes.len());
    assert_eq!(third.unwrap().get::<_, i32>(0), 3);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn non_standard_hostaddr_is_refused_and_nul_errors_keep_secrets_private() {
    for bad in [
        "host=127.0.0.1 hostaddr=0x08080808 user=x",
        "host=127.0.0.1 hostaddr=134744072 user=x",
        "host=127.0.0.1 hostaddr=127.1 user=x",
        "host=127.0.0.1 hostaddr=garbage user=x",
    ] {
        assert!(bad.parse::<Config>().is_err(), "{bad}");
    }
    assert!(
        "host=127.0.0.1 hostaddr=127.0.0.1,::1 user=x"
            .parse::<Config>()
            .is_ok()
    );

    let err = "postgres://alice:SECRET_PW@127.0.0.1:5432/db\0x"
        .parse::<Config>()
        .err()
        .unwrap();
    let dbg = format!("{err:?}");
    assert!(
        !dbg.contains("SECRET_PW") && !dbg.contains("83, 69, 67, 82"),
        "{dbg}"
    );

    let mut cfg = Config::new();
    cfg.host_path("/tmp/ok")
        .user("alice")
        .dbname("db\0bad")
        .options("SECRET_OPT");
    let err = cfg.connect().await.err().unwrap();
    let dbg = format!("{err:?}");
    assert!(
        !dbg.contains("SECRET_OPT") && !dbg.contains("83, 69, 67, 82"),
        "{dbg}"
    );
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_protocol_error_after_an_error_response_does_not_hang() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut len_buf = [0u8; 4];
        s.read_exact(&mut len_buf).unwrap();
        let n = u32::from_be_bytes(len_buf) as usize;
        s.read_exact(&mut vec![0u8; n - 4]).unwrap();
        // AuthOk + ReadyForQuery('I')
        s.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0, b'Z', 0, 0, 0, 5, b'I'])
            .unwrap();
        s.flush().unwrap();
        // Drain client Parse/Bind/Execute/Sync
        loop {
            let mut h = [0u8; 5];
            s.read_exact(&mut h).unwrap();
            let n = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
            s.read_exact(&mut vec![0u8; n - 4]).unwrap();
            if h[0] == b'S' {
                break;
            }
        }
        // Valid ErrorResponse followed in the same packet by an invalid message tag (0x00).
        let err_body = b"SERROR\0C42000\0Mboom\0\0";
        let mut out = vec![b'E'];
        out.extend(((err_body.len() + 4) as u32).to_be_bytes());
        out.extend(err_body);
        out.extend([0u8, 0, 0, 0, 4]);
        s.write_all(&out).unwrap();
        s.flush().unwrap();
        let _ = s.shutdown(Shutdown::Both);
    });
    let (db, conn) = soon(connect(&format!(
        "host=127.0.0.1 port={port} user=x dbname=x"
    )))
    .await
    .unwrap();
    let driver = tokio::spawn(conn);
    assert!(soon(db.query("SELECT 1", &[])).await.is_err());
    assert!(db.is_closed());
    assert!(soon(driver).await.unwrap().is_err());
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_notification_flood_is_drained() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut len_buf = [0u8; 4];
        s.read_exact(&mut len_buf).unwrap();
        let n = u32::from_be_bytes(len_buf) as usize;
        s.read_exact(&mut vec![0u8; n - 4]).unwrap();
        s.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0, b'Z', 0, 0, 0, 5, b'I'])
            .unwrap();
        // Send 20,000 x 1 KiB NotificationResponse ('A') messages (~20 MiB).
        let mut body = 1_i32.to_be_bytes().to_vec();
        body.extend(b"c\0");
        body.extend(vec![b'a'; 1024]);
        body.push(0);
        let mut note = vec![b'A'];
        note.extend(((body.len() + 4) as u32).to_be_bytes());
        note.extend(body);
        for _ in 0..20_000 {
            if s.write_all(&note).is_err() {
                return;
            }
        }
        s.flush().unwrap();
        loop {
            let mut h = [0u8; 5];
            if s.read_exact(&mut h).is_err() {
                return;
            }
            let n = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
            if s.read_exact(&mut vec![0u8; n - 4]).is_err() {
                return;
            }
            if h[0] == b'S' {
                break;
            }
        }
        let mut reply = vec![b'1', 0, 0, 0, 4, b'2', 0, 0, 0, 4];
        reply.extend([b'C', 0, 0, 0, 7, b'O', b'K', 0]);
        reply.extend([b'Z', 0, 0, 0, 5, b'I']);
        let _ = s.write_all(&reply);
        let _ = s.flush();
        let _ = std::io::copy(&mut s, &mut std::io::sink());
    });
    let rss = || {
        let mut info: libc::rusage = unsafe { std::mem::zeroed() };
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut info) };
        info.ru_maxrss as usize
    };
    let (db, conn) = soon(connect(&format!(
        "host=127.0.0.1 port={port} user=x dbname=x"
    )))
    .await
    .unwrap();
    let driver = tokio::spawn(conn);
    let before = rss();
    soon(db.execute("SELECT 1", &[])).await.unwrap();
    let after = rss();
    // On macOS ru_maxrss is bytes; on Linux it is KiB — both stay well under 10 MiB delta.
    let limit = if cfg!(target_os = "macos") {
        10 * 1024 * 1024
    } else {
        10 * 1024
    };
    assert!(
        after.saturating_sub(before) < limit,
        "notifications were not drained: rss {before} -> {after}"
    );
    drop(db);
    soon(driver).await.unwrap().unwrap();
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn notifications_arrive_while_nothing_is_asked_and_end_with_the_connection() {
    let config: Config = server().parse().unwrap();
    let (listening, connection, mut heard) = config.connect_listening().await.unwrap();
    tokio::spawn(connection);
    let other = open(&server()).await;
    let channel = format!("heard_{}", pid(&listening).await);
    listening
        .execute(&format!("LISTEN {channel}"), &[])
        .await
        .unwrap();
    // Far more than one read of the socket takes in.
    other
        .execute(
            &format!("SELECT pg_notify('{channel}', n || repeat('x', 4000)) FROM generate_series(1, 200) n"),
            &[],
        )
        .await
        .unwrap();
    for n in 1..=200 {
        let said = soon(heard.recv()).await.unwrap();
        assert_eq!(said, format!("{n}{}", "x".repeat(4000)));
    }
    // One whose answer and notification come together: nothing wakes the connection again.
    listening
        .execute(&format!("SELECT pg_notify('{channel}', 'own')"), &[])
        .await
        .unwrap();
    assert_eq!(soon(heard.recv()).await.as_deref(), Some("own"));
    let backend = pid(&listening).await;
    other
        .execute("SELECT pg_terminate_backend($1)", &[&backend])
        .await
        .unwrap();
    assert_eq!(soon(heard.recv()).await, None);
}

#[tokio::test]
#[ignore = "needs PostgreSQL"]
async fn a_rejected_last_statement_never_commits_the_write() {
    let mut db = open(&server()).await;
    db.batch_execute("CREATE TEMP TABLE writes(n int)")
        .await
        .unwrap();
    for sql in ["SELECT 1\0", "SELECT 1/0"] {
        let tx = db.transaction().await.unwrap();
        tx.execute("INSERT INTO writes VALUES (1)", &[])
            .await
            .unwrap();
        assert!(tx.commit_after(sql, &[]).await.is_err());
        assert!(
            db.query("SELECT * FROM writes", &[])
                .await
                .unwrap()
                .is_empty()
        );
    }
}
