//! `EndpointSecretsStore` on Postgres: the `webhook_endpoint_secrets` rows of an endpoint the service has checked
//! belongs to the caller's organization.

use chrono::{DateTime, Utc};
use diesel::QueryableByName;
use diesel::sql_types::{Bytea, Text, Timestamptz};
use diesel_async::{AsyncPgConnection, RunQueryDsl};
use shared::Timestamp;
use shared::hash::SecretKeys;
use webhooks::{EndpointSecret, NativeEndpointSecretsStore, NewSecret, StoreError};

use super::{SealedSecret, seal};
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

impl NativeEndpointSecretsStore for PgEndpointSecretsStore {
    async fn create(&self, endpoint: &str, secret: &NewSecret) -> Result<(), StoreError> {
        let sealed = seal(&self.keys, endpoint, secret)?;
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        insert(&mut conn, endpoint, &secret.id, &sealed).await.map_err(diesel_be)
    }

    async fn list(&self, endpoint: &str) -> Result<Vec<EndpointSecret>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<Listed> = diesel::sql_query(
            "SELECT secret_id, endpoint_id, created_at FROM webhook_endpoint_secrets
             WHERE endpoint_id = $1 ORDER BY created_at, secret_id",
        )
        .bind::<Text, _>(endpoint)
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        let listed = rows.into_iter().map(|r| EndpointSecret {
            id: r.secret_id,
            endpoint_id: r.endpoint_id,
            created_at: Timestamp::from_datetime(r.created_at),
        });
        Ok(listed.collect())
    }

    async fn delete(&self, endpoint: &str, secret: &str) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let gone = diesel::sql_query(
            "DELETE FROM webhook_endpoint_secrets WHERE endpoint_id = $1 AND secret_id = $2",
        )
        .bind::<Text, _>(endpoint)
        .bind::<Text, _>(secret)
        .execute(&mut *conn)
        .await
        .map_err(diesel_be)?;
        match gone {
            0 => Err(StoreError::NotFound(format!("secret {secret} of webhook endpoint {endpoint}"))),
            _ => Ok(()),
        }
    }
}
