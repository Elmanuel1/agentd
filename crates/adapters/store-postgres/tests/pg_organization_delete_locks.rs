//! An organization's delete, while a write in one of its workspaces adds a webhook delivery, refuses the
//! organization as not empty and neither is aborted as a deadlock. Gated by `AGENTD_PG_TESTS=1` + `DATABASE_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::time::Duration;

use ::organizations::registry::{OrganizationsStore, StoreError};
use diesel::sql_types::{BigInt, Text};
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
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

#[tokio::test]
async fn a_credential_write_adding_a_delivery_commits_and_its_organization_s_delete_is_refused() {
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
    let store = PgOrganizationsStore::new(pg.clone());
    let id = OrgId::new(&org);
    // The delete is refused by the organization's foreign keys without waiting on the credential the archive holds.
    let refused = tokio::time::timeout(Duration::from_secs(10), store.delete(&id)).await;
    assert!(
        matches!(refused, Ok(Err(StoreError::NotEmpty(..)))),
        "the organization's delete, while the archive is open: {refused:?}"
    );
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

    let left: Count = diesel::sql_query(
        "SELECT (SELECT count(*) FROM organizations WHERE org_id = $1)
              + (SELECT count(*) FROM webhook_deliveries WHERE webhook_id = 'whe_' || $1) AS n",
    )
    .bind::<Text, _>(&org)
    .get_result(&mut setup)
    .await
    .unwrap();
    assert_eq!(left.n, 2, "the organization and the archive's delivery stay");
}
