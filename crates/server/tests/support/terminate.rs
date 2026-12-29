use std::time::Duration;

/// Ends the connection `pid` once it waits for a lock that `lock` holds.
pub async fn when_blocked(lock: &impl tokio_postgres::GenericClient, pid: i32) {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let blocked = lock
                .query_one(
                    "SELECT pg_backend_pid() = ANY(pg_blocking_pids($1))",
                    &[&pid],
                )
                .await
                .unwrap();
            if blocked.get::<_, bool>(0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("request never reached the held lock");
    assert!(
        lock.query_one("SELECT pg_terminate_backend($1, 10000)", &[&pid])
            .await
            .unwrap()
            .get::<_, bool>(0)
    );
}
