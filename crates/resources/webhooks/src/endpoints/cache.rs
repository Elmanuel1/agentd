//! The endpoints the sender posts to, kept in memory so a send reads neither Postgres nor a secret. An endpoint is
//! fetched, its secrets opened, the first time a delivery needs it, then held for a fixed time; one that is gone or
//! disabled is held as gone for that time too, so a backlog of its deliveries reads it once. At most
//! [`CAPACITY`] endpoints are held; past that the least used go first.

use std::sync::Arc;
use std::time::Duration;

use moka::future::Cache;

use super::store::{StoreError, WebhookEndpointsStore};
use super::types::Endpoint;

/// The most endpoints a replica holds.
pub const CAPACITY: u64 = 10_000;

/// Each replica's copy of the endpoints it has sent to lately.
pub struct EndpointCache {
    store: Arc<dyn WebhookEndpointsStore>,
    held: Cache<String, Option<Arc<Endpoint>>>,
}

impl std::fmt::Debug for EndpointCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EndpointCache").finish_non_exhaustive()
    }
}

impl EndpointCache {
    /// Empty, over `store`, holding each endpoint for `ttl` after it is fetched.
    pub fn new(store: Arc<dyn WebhookEndpointsStore>, ttl: Duration) -> Arc<Self> {
        Self::with_capacity(store, ttl, CAPACITY)
    }

    fn with_capacity(store: Arc<dyn WebhookEndpointsStore>, ttl: Duration, capacity: u64) -> Arc<Self> {
        Arc::new(Self { store, held: Cache::builder().max_capacity(capacity).time_to_live(ttl).build() })
    }

    /// The enabled endpoint `key`: held, or fetched and then held; `None` when it is gone or disabled. Deliveries
    /// that miss the same key at once share one fetch; a fetch that fails is not held.
    pub async fn endpoint(&self, key: &str) -> Result<Option<Arc<Endpoint>>, StoreError> {
        self.held
            .try_get_with_by_ref(key, async { Ok(self.store.sending_one(key).await?.map(Arc::new)) })
            .await
            .map_err(|e: Arc<StoreError>| (*e).clone())
    }
}

#[cfg(test)]
mod tests;
