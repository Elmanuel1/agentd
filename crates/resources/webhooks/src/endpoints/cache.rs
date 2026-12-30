//! The endpoints the sender posts to, kept in memory so a send reads neither Postgres nor a secret. An endpoint is
//! fetched, its secrets opened, the first time a delivery needs it, then held for a fixed time; one that is gone or
//! disabled is held as gone for that time too, so a backlog of its deliveries reads it once. At most
//! [`CAPACITY`] endpoints are held; past that the least used go first. A change to an endpoint or its secrets lets
//! the endpoint go at once ([`EndpointCache::forget`]), so the time it is held only bounds a change that was missed.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// How many times endpoints were let go: a fetch that one overlaps reads again.
    forgotten: AtomicU64,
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
        let held = Cache::builder().max_capacity(capacity).time_to_live(ttl).build();
        Arc::new(Self { store, held, forgotten: AtomicU64::new(0) })
    }

    /// The enabled endpoint `key`: held, or fetched and then held; `None` when it is gone or disabled. Deliveries
    /// that miss the same key at once share one fetch; a fetch that fails is not held.
    #[tracing::instrument(
        skip_all,
        name = "webhooks.endpoints::cache::endpoint",
        err(Debug, level = "debug")
    )]
    pub async fn endpoint(&self, key: &str) -> Result<Option<Arc<Endpoint>>, StoreError> {
        self.held
            .try_get_with_by_ref(key, async {
                // A change that commits while this reads is let go before the read ends: read again, so what is
                // held is never older than the change.
                loop {
                    let seen = self.forgotten.load(Ordering::Acquire);
                    let fetched = self.store.sending_one(key).await?.map(Arc::new);
                    if self.forgotten.load(Ordering::Acquire) == seen {
                        return Ok(fetched);
                    }
                }
            })
            .await
            .map_err(|e: Arc<StoreError>| (*e).clone())
    }

    /// Let the endpoint `key` go: it or one of its secrets changed.
    #[tracing::instrument(skip_all, name = "webhooks.endpoints::cache::forget")]
    pub async fn forget(&self, key: &str) {
        self.forgotten.fetch_add(1, Ordering::AcqRel);
        self.held.invalidate(key).await;
    }

    /// Let every endpoint go: changes may have been missed.
    pub fn forget_all(&self) {
        self.forgotten.fetch_add(1, Ordering::AcqRel);
        self.held.invalidate_all();
    }
}

#[cfg(test)]
mod tests;
