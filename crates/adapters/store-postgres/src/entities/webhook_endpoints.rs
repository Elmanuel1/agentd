//! `WebhookEndpointsStore` and `EndpointSecretsStore` on Postgres (V37): the `webhook_endpoints` rows and their
//! secrets, each sealed under the master keys `AGENTD_SECRET_KEYS` with the endpoint and secret ids as its
//! associated data. Every write goes through a write checkout, so the tables' triggers stamp its writer. No foreign
//! key cascades: an endpoint's delete removes its deliveries and secrets by name, in its transaction.

mod changes;
mod secrets;

pub use changes::listen_for_endpoint_changes;
pub use secrets::PgEndpointSecretsStore;

use chrono::{DateTime, Utc};
use diesel::QueryableByName;
use diesel::sql_types::{Bool, Bytea, Text, Timestamptz};
use diesel_async::{AsyncConnection, RunQueryDsl};
use shared::Timestamp;
use shared::hash::SecretKeys;
use shared::ports::secrets::{ExposeSecret, SecretString};
use webhooks::{
    Endpoint, NativeWebhookEndpointsStore, NewSecret, SigningSecret, StoreError, WebhookEndpoint,
};

use super::vault_secrets::cipher::{open_value, seal_value};
use crate::{PgBackend, diesel_be, pool_be};

/// Endpoints in Postgres, their secrets sealed under `keys`.
#[derive(Debug, Clone)]
pub struct PgWebhookEndpointsStore {
    backend: PgBackend,
    keys: SecretKeys,
}

impl PgWebhookEndpointsStore {
    /// Over `backend`, sealing and opening secrets under `keys`.
    pub fn new(backend: PgBackend, keys: SecretKeys) -> Self {
        Self { backend, keys }
    }
}

/// `agentd/webhook-secret/v1/<endpoint>/<secret>`: a value moved to another endpoint or secret row does not open.
fn aad(endpoint: &str, secret: &str) -> Vec<u8> {
    format!("agentd/webhook-secret/v1/{endpoint}/{secret}").into_bytes()
}

/// A sealed secret row's columns.
pub(super) struct SealedSecret {
    pub(super) key_id: String,
    pub(super) salt: Vec<u8>,
    pub(super) sealed_value: Vec<u8>,
}

/// `secret` sealed for `endpoint` under the first master key.
pub(super) fn seal(
    keys: &SecretKeys,
    endpoint: &str,
    secret: &NewSecret,
) -> Result<SealedSecret, StoreError> {
    let (key_id, salt, sealed_value) = seal_value(keys, &aad(endpoint, &secret.id), &secret.value)
        .ok_or_else(|| backend(format!("webhook secret {} could not be sealed", secret.id)))?;
    Ok(SealedSecret { key_id, salt, sealed_value })
}

pub(super) fn backend(why: String) -> StoreError {
    StoreError::Backend(shared::BackendError::new(std::io::Error::other(why)))
}

#[derive(QueryableByName)]
struct Id {
    #[diesel(sql_type = Text)]
    endpoint_id: String,
}

#[derive(QueryableByName)]
struct Row {
    #[diesel(sql_type = Text)]
    endpoint_id: String,
    #[diesel(sql_type = Text)]
    org_id: String,
    #[diesel(sql_type = Text)]
    url: String,
    #[diesel(sql_type = Bool)]
    enabled: bool,
    #[diesel(sql_type = Timestamptz)]
    created_at: DateTime<Utc>,
}

impl From<Row> for WebhookEndpoint {
    fn from(r: Row) -> Self {
        Self {
            id: r.endpoint_id,
            organization_id: r.org_id,
            url: r.url,
            enabled: r.enabled,
            created_at: Timestamp::from_datetime(r.created_at),
        }
    }
}

#[derive(QueryableByName)]
struct Sending {
    #[diesel(sql_type = Text)]
    endpoint_id: String,
    #[diesel(sql_type = Text)]
    org_id: String,
    #[diesel(sql_type = Text)]
    url: String,
    #[diesel(sql_type = Text)]
    secret_id: String,
    #[diesel(sql_type = Text)]
    key_id: String,
    #[diesel(sql_type = Bytea)]
    salt: Vec<u8>,
    #[diesel(sql_type = Bytea)]
    sealed_value: Vec<u8>,
}

const COLUMNS: &str = "endpoint_id, org_id, url, enabled, created_at";

const SENDING: &str = "SELECT e.endpoint_id, e.org_id, e.url, s.secret_id, s.key_id, s.salt, s.sealed_value
     FROM webhook_endpoints e JOIN webhook_endpoint_secrets s ON s.endpoint_id = e.endpoint_id
     WHERE e.enabled";

impl PgWebhookEndpointsStore {
    /// Each endpoint of `rows` (in endpoint order) with the secrets that open. A secret that does not open needs a
    /// person (its master key left the ring, or the row was altered), so it is logged at `ERROR` and left out; an
    /// endpoint none of whose secrets opens is left out, and gets no unsigned delivery.
    fn opened(&self, rows: Vec<Sending>) -> Vec<Endpoint> {
        let mut endpoints: Vec<Endpoint> = Vec::new();
        for r in rows {
            let value = open_value(
                &self.keys,
                &aad(&r.endpoint_id, &r.secret_id),
                &r.key_id,
                &r.salt,
                &r.sealed_value,
            );
            let secret = value.as_ref().and_then(|v: &SecretString| SigningSecret::parse(v.expose_secret()));
            if secret.is_none() {
                tracing::error!(endpoint = %r.endpoint_id, secret = %r.secret_id, key = %r.key_id,
                    "webhooks: an endpoint secret does not open; it signs nothing");
            }
            match endpoints.last_mut().filter(|e| e.key == r.endpoint_id) {
                Some(e) => e.secrets.extend(secret),
                None => endpoints.push(Endpoint {
                    key: r.endpoint_id,
                    organization_id: r.org_id,
                    url: r.url,
                    secrets: secret.into_iter().collect(),
                }),
            }
        }
        endpoints.retain(|e| {
            let signs = !e.secrets.is_empty();
            if !signs {
                tracing::error!(endpoint = %e.key, "webhooks: no secret of the endpoint opens; nothing is sent to it");
            }
            signs
        });
        endpoints
    }
}

impl NativeWebhookEndpointsStore for PgWebhookEndpointsStore {
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::create",
        err(Debug, level = "debug")
    )]
    async fn create(&self, endpoint: &WebhookEndpoint, secret: &NewSecret) -> Result<(), StoreError> {
        let sealed = seal(&self.keys, &endpoint.id, secret)?;
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        conn.transaction::<_, diesel::result::Error, _>(async move |c| {
            let inserted = diesel::sql_query(
                "INSERT INTO webhook_endpoints (endpoint_id, org_id, url, enabled, created_at)
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
            )
            .bind::<Text, _>(&endpoint.id)
            .bind::<Text, _>(&endpoint.organization_id)
            .bind::<Text, _>(&endpoint.url)
            .bind::<Bool, _>(endpoint.enabled)
            .bind::<Timestamptz, _>(endpoint.created_at.as_datetime())
            .execute(c)
            .await?;
            if inserted == 0 {
                // The id is taken, or the organization has an endpoint posting to this URL: name the one that is.
                let held: Vec<Id> = diesel::sql_query(
                    "SELECT endpoint_id FROM webhook_endpoints WHERE endpoint_id = $1 OR (org_id = $2 AND url = $3)
                     ORDER BY endpoint_id = $1 DESC LIMIT 1",
                )
                .bind::<Text, _>(&endpoint.id)
                .bind::<Text, _>(&endpoint.organization_id)
                .bind::<Text, _>(&endpoint.url)
                .load(c)
                .await?;
                let id = held.into_iter().next().map_or_else(|| endpoint.id.clone(), |h| h.endpoint_id);
                return Ok(Err(StoreError::Exists(format!("webhook endpoint {id}"))));
            }
            secrets::insert(c, &endpoint.id, &secret.id, &sealed).await?;
            Ok(Ok(()))
        })
        .await
        .map_err(diesel_be)?
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::list",
        err(Debug, level = "debug")
    )]
    async fn list(&self, org: &str) -> Result<Vec<WebhookEndpoint>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<Row> = diesel::sql_query(format!(
            "SELECT {COLUMNS} FROM webhook_endpoints WHERE org_id = $1 ORDER BY created_at, endpoint_id"
        ))
        .bind::<Text, _>(org)
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::get",
        err(Debug, level = "debug")
    )]
    async fn get(&self, org: &str, id: &str) -> Result<WebhookEndpoint, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<Row> = diesel::sql_query(format!(
            "SELECT {COLUMNS} FROM webhook_endpoints WHERE org_id = $1 AND endpoint_id = $2"
        ))
        .bind::<Text, _>(org)
        .bind::<Text, _>(id)
        .load(&mut conn)
        .await
        .map_err(diesel_be)?;
        rows.into_iter().next().map(Into::into).ok_or_else(|| missing(id))
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::set_enabled",
        err(Debug, level = "debug")
    )]
    async fn set_enabled(&self, org: &str, id: &str, enabled: bool) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let changed = diesel::sql_query(
            "UPDATE webhook_endpoints SET enabled = $3 WHERE org_id = $1 AND endpoint_id = $2",
        )
        .bind::<Text, _>(org)
        .bind::<Text, _>(id)
        .bind::<Bool, _>(enabled)
        .execute(&mut *conn)
        .await
        .map_err(diesel_be)?;
        match changed {
            0 => Err(missing(id)),
            _ => Ok(()),
        }
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::delete",
        err(Debug, level = "debug")
    )]
    async fn delete(&self, org: &str, id: &str) -> Result<(), StoreError> {
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        conn.transaction::<_, diesel::result::Error, _>(async move |c| {
            // The row lock holds off a delivery insert naming the endpoint (its foreign key check takes a key-share
            // lock) until the delete commits.
            let held = diesel::sql_query(
                "SELECT endpoint_id FROM webhook_endpoints WHERE org_id = $1 AND endpoint_id = $2 FOR UPDATE",
            )
            .bind::<Text, _>(org)
            .bind::<Text, _>(id)
            .execute(c)
            .await?;
            if held == 0 {
                return Ok(Err(missing(id)));
            }
            for sql in [
                "DELETE FROM webhook_deliveries WHERE endpoint_key = $1",
                "DELETE FROM webhook_endpoint_secrets WHERE endpoint_id = $1",
                "DELETE FROM webhook_endpoints WHERE endpoint_id = $1",
            ] {
                diesel::sql_query(sql).bind::<Text, _>(id).execute(c).await?;
            }
            Ok(Ok(()))
        })
        .await
        .map_err(diesel_be)?
    }

    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::sending_one",
        err(Debug, level = "debug")
    )]
    async fn sending_one(&self, id: &str) -> Result<Option<Endpoint>, StoreError> {
        let mut conn = self.backend.diesel.get().await.map_err(pool_be)?;
        let rows: Vec<Sending> =
            diesel::sql_query(format!("{SENDING} AND e.endpoint_id = $1 ORDER BY s.created_at, s.secret_id"))
                .bind::<Text, _>(id)
                .load(&mut conn)
                .await
                .map_err(diesel_be)?;
        Ok(self.opened(rows).into_iter().next())
    }
}

pub(super) fn missing(id: &str) -> StoreError {
    StoreError::NotFound(format!("webhook endpoint {id}"))
}

#[derive(QueryableByName)]
struct Sealed {
    #[diesel(sql_type = Text)]
    endpoint_id: String,
    #[diesel(sql_type = Text)]
    secret_id: String,
    #[diesel(sql_type = Text)]
    key_id: String,
    #[diesel(sql_type = Bytea)]
    salt: Vec<u8>,
    #[diesel(sql_type = Bytea)]
    sealed_value: Vec<u8>,
}

impl PgWebhookEndpointsStore {
    /// Seal every secret not under the first master key again, under the first key with a new salt, so an older
    /// key can leave `AGENTD_SECRET_KEYS`. A secret written between its read and its write wins: the write matches
    /// the key id and salt it read. Secrets that do not open stay, and are named with their key.
    #[tracing::instrument(
        skip_all,
        name = "store.postgres.entities::webhook_endpoints::reseal",
        err(Debug, level = "debug")
    )]
    pub async fn reseal(&self) -> Result<crate::Resealed, StoreError> {
        let first = self.keys.first_id().to_owned();
        let mut conn = self.backend.diesel.write().await.map_err(pool_be)?;
        let rows: Vec<Sealed> = diesel::sql_query(
            "SELECT endpoint_id, secret_id, key_id, salt, sealed_value FROM webhook_endpoint_secrets
             WHERE key_id <> $1 ORDER BY endpoint_id, secret_id",
        )
        .bind::<Text, _>(&first)
        .load(&mut *conn)
        .await
        .map_err(diesel_be)?;
        let (mut moved, mut remaining) = (0, Vec::new());
        for r in rows {
            let opened = open_value(
                &self.keys,
                &aad(&r.endpoint_id, &r.secret_id),
                &r.key_id,
                &r.salt,
                &r.sealed_value,
            );
            let Some(value) = opened else {
                remaining.push((format!("{}/{}", r.endpoint_id, r.secret_id), r.key_id));
                continue;
            };
            let next = seal(&self.keys, &r.endpoint_id, &NewSecret { id: r.secret_id.clone(), value })?;
            moved += diesel::sql_query(
                "UPDATE webhook_endpoint_secrets SET key_id = $3, salt = $4, sealed_value = $5
                 WHERE secret_id = $1 AND key_id = $2 AND salt = $6",
            )
            .bind::<Text, _>(&r.secret_id)
            .bind::<Text, _>(&r.key_id)
            .bind::<Text, _>(&next.key_id)
            .bind::<Bytea, _>(&next.salt)
            .bind::<Bytea, _>(&next.sealed_value)
            .bind::<Bytea, _>(&r.salt)
            .execute(&mut *conn)
            .await
            .map_err(diesel_be)?;
        }
        Ok(crate::Resealed { moved, remaining })
    }
}
