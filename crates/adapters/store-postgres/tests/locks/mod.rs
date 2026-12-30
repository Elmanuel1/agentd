//! Waiting until a statement is held up by another connection's lock.

use std::time::Duration;

use diesel::sql_types::{BigInt, Integer};
use diesel_async::RunQueryDsl;
use store_postgres::PgBackend;

/// The Postgres process behind a connection: `SELECT pg_backend_pid() AS pid`.
#[derive(diesel::QueryableByName)]
pub struct Pid {
    #[diesel(sql_type = Integer)]
    pub pid: i32,
}

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Return once a statement waits on a lock `holder` has; panic when none does within 5 seconds.
pub async fn until_one_waits_on(pg: &PgBackend, holder: &Pid) {
    let mut watcher = pg.diesel.get().await.unwrap();
    for _ in 0..200 {
        let waiting: Count = diesel::sql_query(
            "SELECT count(*) AS n FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
        )
        .bind::<Integer, _>(holder.pid)
        .get_result(&mut *watcher)
        .await
        .unwrap();
        if waiting.n > 0 {
            assert_eq!(waiting.n, 1, "one statement waits");
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("nothing waits on the lock");
}
