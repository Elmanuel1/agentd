//! The endpoints the sender posts to, held in memory and reloaded whole on a fixed interval, so a send reads
//! neither Postgres nor a secret. An endpoint missing from the last load (made since) is fetched on its first
//! delivery and kept until the next reload; one that is gone or disabled is kept as gone, so a backlog of its
//! deliveries reads it once. A fetch that a reload overtakes is not kept: the reload's view is newer.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::RwLock;
use tokio::task::JoinHandle;

use super::store::{StoreError, WebhookEndpointsStore};
use super::types::Endpoint;

/// Every replica's copy of the enabled endpoints.
pub struct EndpointCache {
    store: Arc<dyn WebhookEndpointsStore>,
    held: RwLock<Held>,
}

/// What is held, and how many reloads have replaced it.
#[derive(Default)]
struct Held {
    reloads: u64,
    endpoints: HashMap<String, Option<Arc<Endpoint>>>,
}

impl std::fmt::Debug for EndpointCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EndpointCache").finish_non_exhaustive()
    }
}

impl EndpointCache {
    /// Empty, over `store`: [`Self::reload`] or [`Self::spawn`] fills it.
    pub fn new(store: Arc<dyn WebhookEndpointsStore>) -> Arc<Self> {
        Arc::new(Self { store, held: RwLock::new(Held::default()) })
    }

    /// Reload now, then every `every`. A failed load keeps the endpoints last loaded.
    pub fn spawn(self: &Arc<Self>, every: Duration) -> JoinHandle<()> {
        let me = self.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            loop {
                tick.tick().await;
                if let Err(e) = me.reload().await {
                    tracing::warn!(error = %e, "webhooks: the endpoints did not load; the last ones are kept");
                }
            }
        })
    }

    /// Replace what is held with every enabled endpoint the store has now.
    pub async fn reload(&self) -> Result<(), StoreError> {
        let loaded = self.store.sending().await?;
        let fresh = loaded.into_iter().map(|e| (e.key.clone(), Some(Arc::new(e)))).collect();
        let mut held = self.held.write().await;
        held.reloads += 1;
        held.endpoints = fresh;
        Ok(())
    }

    /// The enabled endpoint `key`: held, or fetched and then held; `None` when it is gone or disabled.
    pub async fn endpoint(&self, key: &str) -> Result<Option<Arc<Endpoint>>, StoreError> {
        loop {
            let reloads = {
                let held = self.held.read().await;
                if let Some(found) = held.endpoints.get(key) {
                    return Ok(found.clone());
                }
                held.reloads
            };
            let fetched = self.store.sending_one(key).await?.map(Arc::new);
            let mut held = self.held.write().await;
            // A reload that finished during the fetch is newer: what it holds wins, and a key it lacks is fetched
            // again against it.
            if held.reloads == reloads {
                return Ok(held.endpoints.entry(key.to_owned()).or_insert(fetched).clone());
            }
        }
    }
}

#[cfg(test)]
mod tests;
