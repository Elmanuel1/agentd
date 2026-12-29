//! store-postgres — PostgreSQL persistence behind the entity store
//! traits.
//!
//! Chosen over DynamoDB when the product is **dashboard-first**: list /
//! filter / sort / search / count are plain SQL (see the `list` queries that
//! use `DISTINCT ON` and indexed columns), instead of a second search copy.
//! Still stateless across replicas — all state is in Postgres — and the
//! multi-replica **exactly-once** claim is a native
//! `INSERT … ON CONFLICT DO NOTHING`.
//!
//! Queries use **Diesel** (typed DSL over `crate::schema`, the jOOQ analog):
//! codegen-style typed schema + compile-time-checked queries, no ORM runtime
//! behaviour. **Flyway** owns the migrations (`migrations/V*.sql`, Postgres 16
//! / Flyway 11) and `crate::schema` mirrors them — the same Flyway → jOOQ
//! split as the tosspaper Java stack. This crate never creates tables.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

mod checkout;
mod conninfo;
pub mod entities;
mod load;
mod pool;
pub mod schema;
mod slot;
mod sweep;
mod target;
mod tls;
mod tracked;

pub use checkout::{DieselPgPool, PooledConnection};
pub use conninfo::redacted;
pub use load::PgLoad;
pub use pool::{PgObserver, PoolSettings};
pub use slot::{Slot, read_slot};
pub use sweep::Sweep;
pub use tracked::tracked_tables;

pub use entities::admin_keys::PgAdminKeysStore;
pub use entities::agents::PgAgentsStore;
pub use entities::api_keys::PgApiKeysStore;
pub use entities::deployments::PgDeploymentsStore;
pub use entities::dreams::PgDreamsStore;
pub use entities::environment_keys::PgEnvironmentKeysStore;
pub use entities::environments::PgEnvironmentsStore;
pub use entities::files::PgFilesStore;
pub use entities::fire_claims::PgFireClaims;
pub use entities::loop_steps::PgSteps;
pub use entities::mcp_connections::PgMcpConnections;
pub use entities::memory::PgMemoryStore;
pub use entities::organizations::PgOrganizationsStore;
pub use entities::run_lock::PgRunLock;
pub use entities::schedules::PgScheduler;
pub use entities::schedules::outbox::ScheduleOutbox;
pub use entities::session_events::PgSessionEventLog;
pub use entities::sessions::PgSessionsStore;
pub use entities::skill_versions::PgSkillVersionsStore;
pub use entities::skills::PgSkillsStore;
pub use entities::user_profiles::PgUserProfilesStore;
pub use entities::vault_secrets::{PgSecretStore, Resealed};
pub use entities::vaults::PgVaultsStore;
pub use entities::webhook_deliveries::PgDeliveryMarks;
pub use entities::webhook_endpoints::{
    PgEndpointSecretsStore, PgWebhookEndpointsStore, listen_for_endpoint_changes,
};
pub use entities::work_items::PgWorkStore;
pub use entities::workspaces::PgWorkspacesStore;

/// Shared diesel-async connection pool (tokio-postgres). All entity stores go
/// through Diesel — the typed schema lives in `crate::schema`.
#[derive(Clone)]
pub struct PgBackend {
    /// The diesel-async pool.
    pub diesel: DieselPgPool,
    /// Where the pool connects, for a connection of its own.
    pub(crate) target: std::sync::Arc<target::Target>,
}

impl std::fmt::Debug for PgBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PgBackend").finish_non_exhaustive()
    }
}

/// Connection errors.
#[derive(Debug, thiserror::Error)]
pub enum PgError {
    /// Could not connect.
    #[error("connect: {0}")]
    Connect(String),
    /// A query at boot failed.
    #[error("query: {0}")]
    Query(String),
}

/// Map a Diesel query error to a store `Backend` variant, preserving it as the
/// error's `source()`. Generic over the entity `StoreError` so every entity can
/// reuse it.
pub(crate) fn diesel_be<E: FromBackend>(e: diesel::result::Error) -> E {
    E::backend(shared::BackendError::new(e))
}

/// Map a diesel-async pool checkout error to a store `Backend` variant.
pub(crate) fn pool_be<E: FromBackend>(e: diesel_async::pooled_connection::deadpool::PoolError) -> E {
    E::backend(shared::BackendError::new(e))
}

/// Entity `StoreError`s that carry a `Backend(BackendError)` variant.
pub(crate) trait FromBackend {
    fn backend(source: shared::BackendError) -> Self;
}

macro_rules! from_backend {
    ($($t:ty),+ $(,)?) => {$(
        impl FromBackend for $t {
            fn backend(source: shared::BackendError) -> Self {
                Self::Backend(source)
            }
        }
    )+};
}

from_backend!(
    agents::store::StoreError,
    api_keys::StoreError,
    deployments::store::StoreError,
    files::store::StoreError,
    environments::store::StoreError,
    vaults::store::StoreError,
    skills::StoreError,
    sessions::store::StoreError,
    dreams::store::StoreError,
    memory::store::StoreError,
    organizations::workspaces::StoreError,
    organizations::registry::StoreError,
    work::store::StoreError,
    webhooks::StoreError,
    user_profiles::store::StoreError,
);

/// Serialize a snake_case enum to its wire string for a filter column
/// (e.g. `EnvironmentState::Active` → `"active"`). Falls back to `""` for
/// non-string serializations, which never happens for these tag enums.
pub(crate) fn enum_str<T: serde::Serialize>(value: &T) -> String {
    serde_json::to_value(value).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

/// Deserialize a `doc` jsonb value into a wire type. Generic over the entity
/// `StoreError` (inferred from the call's `?` context).
pub(crate) fn parse_doc<T: serde::de::DeserializeOwned, E: FromBackend>(
    doc: serde_json::Value,
) -> Result<T, E> {
    serde_json::from_value(doc).map_err(|e| E::backend(shared::BackendError::new(e)))
}

/// One `doc` column read by a raw SQL query.
#[derive(diesel::QueryableByName)]
pub(crate) struct DocRow {
    #[diesel(sql_type = diesel::sql_types::Jsonb)]
    pub(crate) doc: serde_json::Value,
}

/// Serialize a wire type into a `doc` jsonb value.
pub(crate) fn to_doc<T: serde::Serialize, E: FromBackend>(v: &T) -> Result<serde_json::Value, E> {
    serde_json::to_value(v).map_err(|e| E::backend(shared::BackendError::new(e)))
}

/// Postgres `jsonb` cannot hold U+0000 and refuses the whole insert, so a tool
/// result that printed a NUL byte would fail its session. Each NUL becomes U+FFFD.
pub(crate) fn replace_nul(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::String(s) if s.contains('\0') => *s = s.replace('\0', "\u{FFFD}"),
        serde_json::Value::Array(items) => items.iter_mut().for_each(replace_nul),
        serde_json::Value::Object(map) => {
            if map.keys().any(|k| k.contains('\0')) {
                *map =
                    std::mem::take(map).into_iter().map(|(k, v)| (k.replace('\0', "\u{FFFD}"), v)).collect();
            }
            map.values_mut().for_each(replace_nul);
        }
        _ => {}
    }
}

/// Map an object-store error into the entity `Backend` variant.
pub(crate) fn blob_be<E: FromBackend>(e: shared::ports::blobs::BlobError) -> E {
    E::backend(shared::BackendError::new(e))
}

/// Map a secret-store error, or unreadable secret material, into the entity
/// `Backend` variant.
pub(crate) fn secret_be<E: FromBackend, S: std::error::Error + Send + Sync + 'static>(e: S) -> E {
    E::backend(shared::BackendError::new(e))
}

#[cfg(test)]
mod nul_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nul_characters_become_the_replacement_character_at_any_depth() {
        let mut doc = json!({"type": "user.tool_result", "content": [{"text": "a\0b"}], "k\0": 1});
        replace_nul(&mut doc);
        assert_eq!(
            doc,
            json!({"type": "user.tool_result", "content": [{"text": "a\u{FFFD}b"}], "k\u{FFFD}": 1})
        );
    }

    #[test]
    fn a_doc_without_nul_characters_is_unchanged() {
        let mut doc = json!({"type": "agent.message", "n": 3, "ok": true, "x": null});
        let before = doc.clone();
        replace_nul(&mut doc);
        assert_eq!(doc, before);
    }
}
