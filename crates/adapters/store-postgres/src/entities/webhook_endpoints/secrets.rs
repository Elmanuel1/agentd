//! `EndpointSecretsStore` on Postgres: the `webhook_endpoint_secrets` rows of an organization's endpoint. A write
//! locks the endpoint's row first, so two writes to one endpoint's secrets run one after the other.

use chrono::{DateTime, Utc};
use diesel::QueryableByName;
use diesel::sql_types::{Bytea, Text, Timestamptz};
use diesel_async::{AsyncConnection, AsyncPgConnection, RunQueryDsl};
use shared::Timestamp;
use shared::hash::SecretKeys;
use webhooks::{EndpointSecret, NativeEndpointSecretsStore, NewSecret, StoreError};

use super::{SealedSecret, missing, seal};
use crate::{PgBackend, diesel_be, pool_be};

/// Endpoint secrets in Postgres, sealed under `keys`.
#[derive(Debug, Clone)]
pub struct PgEndpointSecretsStore {
    backend: PgBackend,
    keys: SecretKeys,
}

impl PgEndpointSecretsStore {
    /// Over `backend`, sealing under `keys`.
    pub fn new(backend: PgBackend, keys: SecretKeys) -> Self {
        Self { backend, keys }
    }
}

/// The sealed secret `secret` of `endpoint`, on `c`.
#[tracing::instrument(
    skip_all,
    name = "store.postgres.entities::webhook_endpoints::secrets::insert",
    err(Debug, level = "debug")
)]
pub(super) async fn insert(
    c: &mut AsyncPgConnection,
    endpoint: &str,
    secret: &str,
    sealed: &SealedSecret,
) -> Result<(), diesel::result::Error> {
    diesel::sql_query(
        "INSERT INTO webhook_endpoint_secrets (secret_id, endpoint_id, key_id, salt, sealed_value, created_at)
         VALUES ($1, $2, $3, $4, $5, now())",
    )
    .bind::<Text, _>(secret)
    .bind::<Text, _>(endpoint)
    .bind::<Text, _>(&sealed.key_id)
    .bind::<Bytea, _>(&sealed.salt)
    .bind::<Bytea, _>(&sealed.sealed_value)
    .execute(c)
    .await
    .map(drop)
}

#[derive(QueryableByName)]
struct Listed {
    #[diesel(sql_type = Text)]
    secret_id: String,
    #[diesel(sql_type = Text)]
    endpoint_id: String,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

/// The secrets of `org`'s endpoint `endpoint`, or `None` when the endpoint is not `org`'s. `lock` holds the
/// endpoint's row until the transaction ends.
#[tracing::instrument(
    skip_all,
    name = "store.postgres.entities::webhook_endpoints::secrets::held",
    err(Debug, level = "debug")
)]
async fn held(
    c: &mut AsyncPgConnection,
    org: &str,
    endpoint: &str,
    lock: bool,
) -> Result<Option<Vec<EndpointSecret>>, diesel::result::Error> {
    let found = diesel::sql_query(format!(
        "SELECT endpoint_id FROM webhook_endpoints WHERE org_id = $1 AND endpoint_id = $2{}",
        if lock { " FOR UPDATE" } else { "" }
    ))
    .bind::<Text, _>(org)
    .bind::<Text, _>(endpoint)
    .execute(c)
    .await?;
    if found == 0 {
        return Ok(None);
    }
    // Scoped by organization too, so an unlocked read never lists another organization's endpoint made since.
    let rows: Vec<Listed> = diesel::sql_query(
        "SELECT s.secret_id, s.endpoint_id, s.created_at
         FROM webhook_endpoint_secrets s JOIN webhook_endpoints e ON e.endpoint_id = s.endpoint_id
         WHERE s.endpoint_id = $1 AND e.org_id = $2 ORDER BY s.created_at, s.secret_id",
    )
    .bind::<Text, _>(endpoint)
    .bind::<Text, _>(org)
    .load(c)
    .await?;
    let listed = rows.into_iter().map(|r| EndpointSecret {
        id: r.secret_id,
        endpoint_id: r.endpoint_id,
        created_at: Timestamp::from_datetime(r.created_at),
    });
    Ok(Some(listed.collect()))
}

impl NativeEndpointSecretsStore for PgEndpointSecretsStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::secrets::create",
        err(Debug, level = "debug")
    )]
    async fn create(
        &self,
        org: &str,
        endpoint: &str,
        secret: &NewSecret,
        at_most: usize,
    ) -> Result<bool, StoreError> {
        let sealed = seal(&self.keys, endpoint, secret)?;
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        conn.transaction::<_, diesel::result::Error, _>(async move |c| {
            let Some(secrets) = held(c, org, endpoint, true).await? else {
                return Ok(Err(missing(endpoint)));
            };
            if secrets.len() >= at_most {
                return Ok(Ok(false));
            }
            insert(c, endpoint, &secret.id, &sealed).await?;
            Ok(Ok(true))
        })
        .await
        .map_err(diesel_be)?
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::secrets::list",
        err(Debug, level = "debug")
    )]
    async fn list(&self, org: &str, endpoint: &str) -> Result<Vec<EndpointSecret>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        conn.transaction::<_, diesel::result::Error, _>(async move |c| held(c, org, endpoint, false).await)
            .await
            .map_err(diesel_be)?
            .ok_or_else(|| missing(endpoint))
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::secrets::delete",
        err(Debug, level = "debug")
    )]
    async fn delete(
        &self,
        org: &str,
        endpoint: &str,
        secret: &str,
        at_least: usize,
    ) -> Result<bool, StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        conn.transaction::<_, diesel::result::Error, _>(async move |c| {
            let Some(secrets) = held(c, org, endpoint, true).await? else {
                return Ok(Err(missing(endpoint)));
            };
            if !secrets.iter().any(|s| s.id == secret) {
                return Ok(Err(StoreError::NotFound(format!(
                    "secret {secret} of webhook endpoint {endpoint}"
                ))));
            }
            if secrets.len() <= at_least {
                return Ok(Ok(false));
            }
            diesel::sql_query(
                "DELETE FROM webhook_endpoint_secrets WHERE endpoint_id = $1 AND secret_id = $2",
            )
            .bind::<Text, _>(endpoint)
            .bind::<Text, _>(secret)
            .execute(c)
            .await?;
            Ok(Ok(true))
        })
        .await
        .map_err(diesel_be)?
    }
}
