//! An organization's delete and a write in one of its workspaces that adds a webhook delivery take their locks in
//! one order, so neither is aborted as a deadlock. Gated by `AGENTD_PG_TESTS=1` + `DATABASE_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::Duration;

use ::organizations::registry::OrganizationsStore;
use diesel::sql_types::{BigInt, Integer, Text};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use shared::{OrgId, Timestamp};
use store_postgres::{PgBackend, PgOrganizationsStore};

fn url() -> Option<String> {
    let on = std::env::var("AGENTD_PG_TESTS").as_deref() == Ok("1");
    on.then(|| std::env::var("DATABASE_URL").ok()).flatten()
}

async fn run(conn: &mut AsyncPgConnection, sql: &str, a: &str) -> Result<usize, diesel::result::Error> {
    diesel::sql_query(sql).bind::<Text, _>(a).execute(conn).await
}

#[derive(diesel::QueryableByName)]
struct Pid {
    #[diesel(sql_type = Integer)]
    pid: i32,
}

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

#[tokio::test]
async fn a_credential_write_adding_a_delivery_does_not_deadlock_with_its_organization_s_delete() {
    let Some(url) = url() else { return };
    let pg = PgBackend::connect(&url).await.unwrap();
    let t = Timestamp::now().as_datetime().timestamp_nanos_opt().unwrap();
    let org = format!("org_l{t}");
    PgOrganizationsStore::new(pg.clone()).create(&OrgId::new(&org)).await.unwrap();
    let mut setup = AsyncPgConnection::establish(&url).await.unwrap();
    for sql in [
        "INSERT INTO workspaces (org_id, workspace_id, created_at, doc) VALUES ($1, 'wrkspc_' || $1, now(), '{}')",
        "INSERT INTO webhook_endpoints (endpoint_id, org_id, url) VALUES ('whep_' || $1, $1, 'https://h.example.com')",
        "INSERT INTO credentials (workspace_id, vault_id, credential_id, display_name, has_secret, created_at, doc)
         VALUES ('wrkspc_' || $1, 'vlt_l', 'vcrd_l', 'c', true, now(), '{}')",
    ] {
        run(&mut setup, sql, &org).await.unwrap();
    }

    // A credential's archive: it updates the credential, then writes its delivery in the same transaction.
    let mut archive = AsyncPgConnection::establish(&url).await.unwrap();
    run(&mut archive, "BEGIN", "").await.unwrap();
    run(
        &mut archive,
        "UPDATE credentials SET display_name = 'archived' WHERE workspace_id = 'wrkspc_' || $1",
        &org,
    )
    .await
    .unwrap();
    let archive_pid: Pid =
        diesel::sql_query("SELECT pg_backend_pid() AS pid").get_result(&mut archive).await.unwrap();
    let store = PgOrganizationsStore::new(pg.clone());
    let id = OrgId::new(&org);
    let delete = tokio::spawn(async move { store.delete(&id).await });
    // The delete reaches the credential the archive holds and waits on it.
    let mut blocked = 0;
    for _ in 0..200 {
        let waiting: Count = diesel::sql_query(
            "SELECT count(*) AS n FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
        )
        .bind::<Integer, _>(archive_pid.pid)
        .get_result(&mut setup)
        .await
        .unwrap();
        blocked = waiting.n;
        if blocked > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(blocked, 1, "the organization's delete waits on the archive's credential");
    let delivered = run(
        &mut archive,
        "INSERT INTO webhook_deliveries (webhook_id, endpoint_key, endpoint_url, body, next_attempt_at)
         VALUES ('whe_' || $1, 'whep_' || $1, 'https://h.example.com', '{}', now())",
        &org,
    )
    .await;
    let committed = run(&mut archive, "COMMIT", "").await;
    assert!(delivered.is_ok(), "the archive's delivery: {delivered:?}");
    assert!(committed.is_ok(), "the archive's commit: {committed:?}");
    assert!(delete.await.unwrap().is_ok(), "the organization's delete failed");

    let left: Count = diesel::sql_query(
        "SELECT (SELECT count(*) FROM organizations WHERE org_id = $1)
              + (SELECT count(*) FROM webhook_deliveries WHERE webhook_id = 'whe_' || $1) AS n",
    )
    .bind::<Text, _>(&org)
    .get_result(&mut setup)
    .await
    .unwrap();
    assert_eq!(left.n, 0, "the organization and the archive's delivery are deleted");
}
