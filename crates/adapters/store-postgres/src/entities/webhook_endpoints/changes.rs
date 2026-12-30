//! Each replica's ear on `agentd_webhook_endpoints`: V37's triggers name an endpoint there when it or one of its
//! secrets changes, and the cache lets that endpoint go. Notifications sent while the connection is down are lost,
//! so every (re)connection lets every endpoint go first; the time an endpoint is held bounds the rest.

use std::sync::Arc;
use std::time::Duration;

use tokio::task::JoinHandle;
use webhooks::EndpointCache;

use crate::PgBackend;

/// The channel V37's triggers notify.
const CHANNEL: &str = "agentd_webhook_endpoints";

/// How long a lost or refused connection waits before the next try.
const RETRY: Duration = Duration::from_secs(5);

/// Listen on `pg` for changed endpoints and let each go from `cache`, until the task is aborted.
pub fn listen_for_endpoint_changes(pg: &PgBackend, cache: Arc<EndpointCache>) -> JoinHandle<()> {
    let target = pg.target.clone();
    shared::task::detach(async move {
        loop {
            match target.listen(CHANNEL).await {
                Ok((_client, mut changed)) => {
                    cache.forget_all();
                    while let Some(endpoint) = changed.recv().await {
                        cache.forget(&endpoint).await;
                    }
                    tracing::warn!("webhooks: endpoint changes are not heard until the connection is back");
                }
                Err(e) => tracing::warn!(error = %e, "webhooks: cannot listen for endpoint changes"),
            }
            tokio::time::sleep(RETRY).await;
        }
    })
}
