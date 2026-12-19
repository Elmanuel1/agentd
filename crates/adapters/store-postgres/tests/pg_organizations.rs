//! Organizations over live Postgres: the rows `agentd organization create` makes, the foreign keys
//! every org-scoped row needs, and a delete that removes everything an organization owns. Gated by
//! `AGENTD_PG_TESTS=1` + `DATABASE_URL`; the outbox test also needs `AGENTD_CDC_TESTS=1`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;

use ::api_keys::{AdminKeysService, ApiKeysService, EnvironmentKeysService};
use ::organizations::registry::{OrganizationsStore, StoreError};
use diesel::sql_types::{BigInt, Text};
use diesel_async::RunQueryDsl;
use shared::ports::keys::{KeyPepper, PepperRing};
use shared::{OrgId, Timestamp};
use store_postgres::{
    PgAdminKeysStore, PgApiKeysStore, PgBackend, PgEnvironmentKeysStore, PgOrganizationsStore,
};

fn enabled() -> bool {
    std::env::var("AGENTD_PG_TESTS").as_deref() == Ok("1")
}

async fn backend() -> PgBackend {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
    PgBackend::connect(&url).await.unwrap()
}

fn tag() -> String {
    Timestamp::now().as_datetime().timestamp_nanos_opt().unwrap().to_string()
}

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = BigInt)]
    n: i64,
}

/// Run `sql` with `$1` = `a` and `$2` = `b` on a write checkout.
async fn exec(pg: &PgBackend, sql: &str, a: &str, b: &str) -> Result<usize, diesel::result::Error> {
    let mut conn = pg.diesel.write().await.unwrap();
    diesel::sql_query(sql).bind::<Text, _>(a).bind::<Text, _>(b).execute(&mut *conn).await
}

async fn count(pg: &PgBackend, sql: &str, a: &str) -> i64 {
    let mut conn = pg.diesel.get().await.unwrap();
    let row: Count = diesel::sql_query(sql).bind::<Text, _>(a).get_result(&mut *conn).await.unwrap();
    row.n
}

#[tokio::test]
async fn create_makes_one_row_and_refuses_an_existing_id() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let store = PgOrganizationsStore::new(pg.clone());
    let org = OrgId::new(format!("org_c{}", tag()));
    store.create(&org).await.unwrap();
    let again = store.create(&org).await.unwrap_err();
    assert_eq!(again.to_string(), format!("organization {} already exists", org.as_str()));
    assert_eq!(
        count(&pg, "SELECT count(*) AS n FROM organizations WHERE org_id = $1", org.as_str()).await,
        1
    );
}

#[tokio::test]
async fn every_org_scoped_write_needs_an_existing_organization() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let org = format!("org_none{}", tag());
    let writes = [
        "INSERT INTO workspaces (org_id, workspace_id, created_at, doc) VALUES ($1, $2, now(), '{}')",
        "INSERT INTO environments (org_id, environment_id, name, state, created_at, doc)
         VALUES ($1, $2, 'e', 'active', now(), '{}')",
        "INSERT INTO admin_keys (admin_key_id, org_id, name, key_digest, partial_key_hint, created_at)
         VALUES ($2, $1, 'k', decode(md5($2) || md5($2), 'hex'), 'h', now())",
        "INSERT INTO api_keys (api_key_id, org_id, workspace_id, name, key_digest, partial_key_hint, created_at)
         VALUES ($2, $1, 'wrkspc_x', 'k', decode(md5($2) || md5($2), 'hex'), 'h', now())",
        "INSERT INTO environment_keys (environment_key_id, org_id, workspace_id, environment_id, name, key_digest,
           partial_key_hint, created_at)
         VALUES ($2, $1, 'wrkspc_x', 'env_x', 'k', decode(md5($2) || md5($2), 'hex'), 'h', now())",
        "INSERT INTO work_items (workspace_id, session_id, org_id, environment_id, queue, state, metadata, created_at)
         VALUES ('wrkspc_x', $2, $1, 'env_x', 'q', 'queued', '{}', now())",
        "INSERT INTO webhook_endpoints (endpoint_id, org_id, url) VALUES ($2, $1, 'https://h.example.com')",
    ];
    for (n, sql) in writes.iter().enumerate() {
        let err = exec(&pg, sql, &org, &format!("id_{n}_{}", tag())).await.unwrap_err();
        assert!(err.to_string().contains("foreign key"), "{sql}: {err}");
    }
}

#[tokio::test]
async fn a_key_for_an_unknown_organization_fails_naming_it() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let peppers = Arc::new(PepperRing::single(KeyPepper::new(&[7; 32])));
    let org = format!("org_unknown{}", tag());
    let expected = format!("key store: no organization {org}");
    let keys = ApiKeysService::new(Arc::new(PgApiKeysStore::new(pg.clone())), peppers.clone());
    assert_eq!(keys.create(&org, "wrkspc_x", "ci").await.unwrap_err().to_string(), expected);
    let admin = AdminKeysService::new(Arc::new(PgAdminKeysStore::new(pg.clone())), peppers.clone());
    assert_eq!(admin.create(&org, "ci").await.unwrap_err().to_string(), expected);
    let env = EnvironmentKeysService::new(Arc::new(PgEnvironmentKeysStore::new(pg.clone())), peppers);
    assert_eq!(env.create(&org, "wrkspc_x", "env_x", "ci").await.unwrap_err().to_string(), expected);
}

#[tokio::test]
async fn no_row_goes_with_its_organization_unless_deleted_by_name() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let (org, ws, _) = seeded(&pg).await;
    let err = exec(&pg, "DELETE FROM organizations WHERE org_id = $1 AND $2 <> ''", org.as_str(), "x")
        .await
        .unwrap_err();
    assert!(err.to_string().contains("foreign key"), "{err}");
    let sql = "SELECT count(*) AS n FROM workspaces WHERE workspace_id = $1";
    assert_eq!(count(&pg, sql, &ws).await, 1, "nothing cascaded");
}

#[tokio::test]
async fn deleting_an_unknown_organization_deletes_nothing() {
    if !enabled() {
        return;
    }
    let store = PgOrganizationsStore::new(backend().await);
    let org = OrgId::new(format!("org_gone{}", tag()));
    assert!(matches!(store.delete(&org).await, Err(StoreError::NotFound(id)) if id == org.as_str()));
}

/// An organization with a workspace row, a webhook endpoint with a secret and a delivery, a key naming a
/// workspace with no row, and in those two
/// workspaces a credential, a file, a skill version, a memory version with a blob and one without,
/// a live and an archived deployment and dream, and an agent. Deployment and dream ids carry the
/// workspace id, so no two seeds name the same schedule.
async fn seeded(pg: &PgBackend) -> (OrgId, String, String) {
    let t = tag();
    let (org, ws, keyed) = (format!("org_d{t}"), format!("wrkspc_d{t}"), format!("wrkspc_k{t}"));
    PgOrganizationsStore::new(pg.clone()).create(&OrgId::new(&org)).await.unwrap();
    let rows = [
        "INSERT INTO workspaces (org_id, workspace_id, created_at, doc) VALUES ($1, $2, now(), '{}')",
        "INSERT INTO api_keys (api_key_id, org_id, workspace_id, name, key_digest, partial_key_hint, created_at)
         VALUES ('apikey_' || $2, $1, $2, 'k', decode(md5($2) || md5($2), 'hex'), 'h', now())",
    ];
    exec(pg, rows[0], &org, &ws).await.unwrap();
    let hooks = [
        "INSERT INTO webhook_endpoints (endpoint_id, org_id, url) VALUES ('whep_' || $2, $1, 'https://h.example.com')",
        "INSERT INTO webhook_endpoint_secrets (secret_id, endpoint_id, key_id, salt, sealed_value)
         VALUES ('whsk_' || $2, 'whep_' || $2, 'k1', decode(md5($1) || md5($1), 'hex'), decode(md5($2) || md5($2), 'hex'))",
        "INSERT INTO webhook_deliveries (webhook_id, endpoint_key, endpoint_url, body, next_attempt_at)
         VALUES ('whe_' || $2, 'whep_' || $2, 'https://h.example.com', json_build_object('org', $1::text)::text, now())",
    ];
    for sql in hooks {
        exec(pg, sql, &org, &ws).await.unwrap();
    }
    exec(pg, rows[1], &org, &keyed).await.unwrap();
    let in_workspace = [
        "INSERT INTO credentials (workspace_id, vault_id, credential_id, display_name, has_secret, created_at, doc)
         VALUES ($1, 'vlt_a', 'vcrd_a', 'c', true, now(), $2::jsonb)",
        "INSERT INTO files (workspace_id, file_id, filename, size_bytes, created_at, doc)
         VALUES ($1, 'file_a', 'f', 1, now(), $2::jsonb)",
        "INSERT INTO skill_versions (workspace_id, skill_id, version, created_at, doc)
         VALUES ($1, 'skill_a', 1, now(), $2::jsonb || '{\"id\": \"skver_a\"}')",
        "INSERT INTO memory_versions (workspace_id, store_id, memory_id, version_id, has_blob, created_at, doc)
         VALUES ($1, 'memstore_a', 'mem_a', 'memver_a', true, now(), $2::jsonb),
                ($1, 'memstore_a', 'mem_a', 'memver_b', false, now(), $2::jsonb)",
        "INSERT INTO deployments (workspace_id, deployment_id, name, status, created_at, doc)
         VALUES ($1, 'depl_a' || $1, 'd', 'active', now(), $2::jsonb), ($1, 'depl_b' || $1, 'd', 'archived', now(), $2::jsonb)",
        "INSERT INTO dreams (workspace_id, dream_id, name, status, created_at, doc)
         VALUES ($1, 'drm_a' || $1, 'd', 'active', now(), $2::jsonb), ($1, 'drm_b' || $1, 'd', 'archived', now(), $2::jsonb)",
        "INSERT INTO agents (workspace_id, agent_id, version, name, created_at, doc)
         VALUES ($1, 'agent_a', 1, 'a', now(), $2::jsonb)",
    ];
    for sql in in_workspace {
        exec(pg, sql, &ws, "{}").await.unwrap();
    }
    exec(pg, in_workspace[0], &keyed, "{}").await.unwrap();
    (OrgId::new(org), ws, keyed)
}

#[tokio::test]
async fn a_delete_of_an_organization_that_owns_anything_deletes_nothing_and_names_what_it_owns() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let (org, ws, keyed) = seeded(&pg).await;
    let refused = PgOrganizationsStore::new(pg.clone()).delete(&org).await.unwrap_err();
    assert!(
        matches!(&refused, StoreError::NotEmpty(id, left) if id == org.as_str()
            && *left == vec![("workspaces", 1), ("api_keys", 1), ("webhook_endpoints", 1)]),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "organization {} still owns 1 workspaces, 1 api_keys, 1 webhook_endpoints: nothing was deleted",
            org.as_str()
        )
    );
    for table in ["organizations", "workspaces", "api_keys", "webhook_endpoints"] {
        let sql = format!("SELECT count(*) AS n FROM {table} WHERE org_id = $1");
        assert_eq!(count(&pg, &sql, org.as_str()).await, 1, "{table}");
    }
    let endpoint = format!("whep_{ws}");
    for table in ["webhook_endpoint_secrets WHERE endpoint_id", "webhook_deliveries WHERE endpoint_key"] {
        let sql = format!("SELECT count(*) AS n FROM {table} = $1");
        assert_eq!(count(&pg, &sql, &endpoint).await, 1, "{table}");
    }
    let kept = [("credentials", 2), ("files", 1), ("deployments", 2), ("dreams", 2), ("agents", 1)];
    for (table, n) in kept {
        let sql = format!("SELECT count(*) AS n FROM {table} WHERE workspace_id IN ($1, '{keyed}')");
        assert_eq!(count(&pg, &sql, &ws).await, n, "{table}");
    }
}

#[tokio::test]
async fn an_organization_that_owns_nothing_is_deleted() {
    if !enabled() {
        return;
    }
    let pg = backend().await;
    let store = PgOrganizationsStore::new(pg.clone());
    let org = OrgId::new(format!("org_empty{}", tag()));
    store.create(&org).await.unwrap();
    store.delete(&org).await.unwrap();
    let sql = "SELECT count(*) AS n FROM organizations WHERE org_id = $1";
    assert_eq!(count(&pg, sql, org.as_str()).await, 0);
    assert!(matches!(store.delete(&org).await, Err(StoreError::NotFound(_))));
}

/// A temporary logical slot on a connection of its own, so it goes when the connection closes, on
/// every exit.
async fn slot() -> (diesel_async::AsyncPgConnection, String) {
    use diesel_async::AsyncConnection;
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
    let mut conn = diesel_async::AsyncPgConnection::establish(&url).await.unwrap();
    let name = format!("orgtest{}", tag());
    diesel::sql_query("SELECT 1 FROM pg_create_logical_replication_slot($1, 'test_decoding', true)")
        .bind::<Text, _>(&name)
        .execute(&mut conn)
        .await
        .unwrap();
    (conn, name)
}

/// How many of the slot's changes match `filter`.
async fn changes(slot: &mut (diesel_async::AsyncPgConnection, String), filter: &str) -> i64 {
    let sql =
        format!("SELECT count(*) AS n FROM pg_logical_slot_peek_changes($1, NULL, NULL) WHERE {filter}");
    let row: Count = diesel::sql_query(sql).bind::<Text, _>(&slot.1).get_result(&mut slot.0).await.unwrap();
    row.n
}

#[tokio::test]
async fn an_organization_delete_is_refused_while_an_environment_names_it_and_announced_once_it_is_empty() {
    if !enabled() || std::env::var("AGENTD_CDC_TESTS").as_deref() != Ok("1") {
        return;
    }
    let pg = backend().await;
    let mut slot = slot().await;
    let store = PgOrganizationsStore::new(pg.clone());
    let org = OrgId::new(format!("org_feed{}", tag()));
    store.create(&org).await.unwrap();
    let env = "INSERT INTO environments (org_id, environment_id, name, state, created_at, doc)
               VALUES ($1, $2, 'e', 'active', now(), '{}')";
    exec(&pg, env, org.as_str(), &format!("env_feed{}", tag())).await.unwrap();
    assert!(matches!(store.delete(&org).await, Err(StoreError::NotEmpty(..))));
    exec(&pg, "DELETE FROM environments WHERE org_id = $1 AND $2 = $2", org.as_str(), "").await.unwrap();
    store.delete(&org).await.unwrap();
    let announced = |table: &str| {
        format!(
            "data LIKE 'message:%agentd-history%' AND data LIKE '%\"table\": \"{table}\"%' AND data LIKE '%{}%'",
            org.as_str()
        )
    };
    let orgs = changes(&mut slot, &announced("organizations")).await;
    let envs = changes(&mut slot, &announced("environments")).await;
    assert_eq!((orgs, envs), (1, 1), "each delete is announced once");
}
