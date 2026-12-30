//! Sending a delivery: the change feed hands each new `webhook_deliveries`
//! row here, and its first attempt runs then. A delivery not answered 2xx is
//! sent again twice, about 31 s apart, on a task of its own so the feed keeps
//! moving, each attempt signed anew with its own `webhook-timestamp` and the
//! same `webhook-id`, then dropped (H-3). The first attempt is delivered at
//! least once; a replica that stops during the retries leaves the row with
//! neither `delivered_at` nor `dropped_at`.
//!
//! Each attempt goes to the endpoint's URL as the [`EndpointCache`] holds it
//! at that attempt, never the copy on the row, and only while the endpoint
//! belongs to the event's organization, signed once with each of its secrets, through
//! the same [`Guard`] as MCP calls: an endpoint that resolves to an internal
//! address is refused before any byte is sent, and a redirect is never
//! followed.

use shared::ports::BoxFuture;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use shared::net::{Caller, Guard, Path};
use shared::ports::changes::{Change, ChangeOp, NativeChangeHandler, Source};
use shared::{BackendError, Timestamp};

use super::endpoints::{Endpoint, EndpointCache};
use super::sign::signatures;

/// The attempts a delivery gets.
const ATTEMPTS: i64 = 3;
/// How long one attempt may take.
const TIMEOUT: Duration = Duration::from_secs(10);
/// The `user-agent` live's deliveries carry.
const USER_AGENT: &str = "Claude-Platform";
/// Deliveries retried at once per replica.
const RETRYING: usize = 256;

/// Where a delivery's end is recorded.
pub trait DeliveryMarks: Send + Sync {
    /// The delivery was answered 2xx on attempt `attempt`.
    fn delivered<'a>(
        &'a self,
        webhook_id: &'a str,
        endpoint_key: &'a str,
        attempt: i64,
    ) -> BoxFuture<'a, Result<(), BackendError>>;
    /// The delivery was dropped after `attempt` attempts.
    fn dropped<'a>(
        &'a self,
        webhook_id: &'a str,
        endpoint_key: &'a str,
        attempt: i64,
    ) -> BoxFuture<'a, Result<(), BackendError>>;
}

/// What an adapter implements to provide [`DeliveryMarks`]; the methods are documented there.
pub trait NativeDeliveryMarks: Send + Sync {
    fn delivered(
        &self,
        webhook_id: &str,
        endpoint_key: &str,
        attempt: i64,
    ) -> impl Future<Output = Result<(), BackendError>> + Send;
    fn dropped(
        &self,
        webhook_id: &str,
        endpoint_key: &str,
        attempt: i64,
    ) -> impl Future<Output = Result<(), BackendError>> + Send;
}

impl<T: NativeDeliveryMarks> DeliveryMarks for T {
    fn delivered<'a>(
        &'a self,
        webhook_id: &'a str,
        endpoint_key: &'a str,
        attempt: i64,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(NativeDeliveryMarks::delivered(self, webhook_id, endpoint_key, attempt))
    }
    fn dropped<'a>(
        &'a self,
        webhook_id: &'a str,
        endpoint_key: &'a str,
        attempt: i64,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(NativeDeliveryMarks::dropped(self, webhook_id, endpoint_key, attempt))
    }
}

/// Posts deliveries to their endpoints.
#[derive(Clone)]
pub struct WebhookSender {
    guard: Guard,
    endpoints: Arc<EndpointCache>,
    marks: Arc<dyn DeliveryMarks>,
    spacing: Duration,
    retrying: Arc<tokio::sync::Semaphore>,
}

impl std::fmt::Debug for WebhookSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WebhookSender").field("spacing", &self.spacing).finish_non_exhaustive()
    }
}

impl WebhookSender {
    /// A sender to `endpoints` through `guard`, recording each end in
    /// `marks`, attempts `spacing` apart (live: about 31 s).
    pub fn new(
        endpoints: Arc<EndpointCache>,
        marks: Arc<dyn DeliveryMarks>,
        guard: Guard,
        spacing: Duration,
    ) -> Self {
        crate::metrics::prime();
        Self { guard, endpoints, marks, spacing, retrying: Arc::new(tokio::sync::Semaphore::new(RETRYING)) }
    }

    /// One attempt to `endpoint`, its lookup and its request within one
    /// `TIMEOUT`; false when it was refused, failed, timed out or was not
    /// answered 2xx.
    #[tracing::instrument(skip_all, name = "webhooks.sender::attempt")]
    async fn attempt(&self, id: &str, endpoint: &Endpoint, body: &str) -> bool {
        let sent = tokio::time::timeout(TIMEOUT, self.send(id, endpoint, body)).await;
        sent.unwrap_or_else(|_| {
            tracing::warn!(webhook_id = %id, endpoint = %endpoint.key, "webhooks: an attempt timed out");
            false
        })
    }

    #[tracing::instrument(skip_all, name = "webhooks.sender::send")]
    async fn send(&self, id: &str, endpoint: &Endpoint, body: &str) -> bool {
        let Ok(url) = endpoint.url.parse::<reqwest::Url>() else {
            tracing::warn!(webhook_id = %id, endpoint = %endpoint.key, "webhooks: the endpoint URL does not parse");
            return false;
        };
        let caller = Caller {
            path: Path::Webhook,
            organization: endpoint.organization_id.clone(),
            workspace: String::new(),
            resource: format!("webhook endpoint {}", endpoint.key),
            api_key: None,
        };
        let http = match self.guard.client(&url, TIMEOUT, &caller).await {
            Ok(http) => http,
            Err(e) => {
                tracing::warn!(webhook_id = %id, endpoint = %endpoint.key, error = %e, "webhooks: the endpoint was refused");
                return false;
            }
        };
        let ts = Timestamp::now().as_datetime().timestamp();
        let sent = http
            .post(url)
            .header("user-agent", USER_AGENT)
            .header("content-type", "application/json")
            .header("webhook-id", id)
            .header("webhook-timestamp", ts.to_string())
            .header("webhook-signature", signatures(&endpoint.secrets, id, ts, body))
            .body(body.to_owned())
            .headers(shared::trace::headers())
            .send()
            .await;
        sent.is_ok_and(|r| r.status().is_success())
    }
}

impl NativeChangeHandler for WebhookSender {
    fn source(&self) -> Source {
        Source::Table("webhook_deliveries".into())
    }

    /// A new row is sent; its own marks (updates) are not changes to send.
    /// A store that does not answer leaves the row to the feed's retry.
    #[tracing::instrument(skip_all, name = "webhooks.sender::handle", err(Debug, level = "debug"))]
    async fn handle(&self, change: &Change) -> Result<(), BackendError> {
        let Some(row) = change.after.as_ref().filter(|_| change.op == ChangeOp::Insert) else {
            return Ok(());
        };
        let field = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or_default();
        let (id, key, body) = (field("webhook_id"), field("endpoint_key"), field("body"));
        let Some(endpoint) = self.current(id, key, body).await? else {
            return self.dropped(id, key, 0).await;
        };
        if self.attempt(id, &endpoint, body).await {
            return self.delivered(id, key, 1).await;
        }
        let (me, id, key, body) = (self.clone(), id.to_owned(), key.to_owned(), body.to_owned());
        shared::task::spawn(async move {
            let Ok(_held) = me.retrying.clone().acquire_owned().await else { return };
            if let Err(e) = me.retry(&id, &key, &body).await {
                tracing::warn!(webhook_id = %id, error = %e, "webhooks: a delivery's end could not be recorded");
            }
        });
        Ok(())
    }
}

/// The `data.organization_id` of a delivery's body.
fn organization(body: &str) -> Option<String> {
    let parsed: Value = serde_json::from_str(body).ok()?;
    parsed.pointer("/data/organization_id")?.as_str().map(str::to_owned)
}

impl WebhookSender {
    /// The endpoint `key` as the cache holds it now, when it is enabled and
    /// belongs to the organization of the event in `body`. An endpoint of
    /// another organization means its id was deleted and made again for
    /// another organization while this delivery waited: it is never sent
    /// there, and a person should look.
    #[tracing::instrument(skip_all, name = "webhooks.sender::current", err(Debug, level = "debug"))]
    async fn current(&self, id: &str, key: &str, body: &str) -> Result<Option<Arc<Endpoint>>, BackendError> {
        let Some(endpoint) = self.endpoints.endpoint(key).await.map_err(BackendError::new)? else {
            tracing::info!(webhook_id = %id, endpoint = %key, "webhooks: the endpoint is gone or disabled; dropped");
            return Ok(None);
        };
        if organization(body).as_deref() != Some(endpoint.organization_id.as_str()) {
            tracing::error!(webhook_id = %id, endpoint = %key, organization = %endpoint.organization_id,
                "webhooks: the endpoint belongs to another organization than the event; dropped");
            return Ok(None);
        }
        Ok(Some(endpoint))
    }

    /// The attempts after the first, `spacing` apart, each to the endpoint as
    /// it is then, then the delivery's end. The feed has already moved past
    /// the row, so an endpoint that cannot be read counts as a failed attempt
    /// rather than ending the retries with no mark.
    #[tracing::instrument(skip_all, name = "webhooks.sender::retry", err(Debug, level = "debug"))]
    async fn retry(&self, id: &str, key: &str, body: &str) -> Result<(), BackendError> {
        for attempt in 2..=ATTEMPTS {
            tokio::time::sleep(self.spacing).await;
            let endpoint = match self.current(id, key, body).await {
                Ok(Some(endpoint)) => endpoint,
                Ok(None) => return self.dropped(id, key, attempt - 1).await,
                Err(e) => {
                    tracing::warn!(webhook_id = %id, endpoint = %key, attempt, error = %e,
                        "webhooks: the endpoint could not be read; the attempt counts as failed");
                    continue;
                }
            };
            if self.attempt(id, &endpoint, body).await {
                return self.delivered(id, key, attempt).await;
            }
        }
        tracing::info!(webhook_id = %id, endpoint = %key, "webhooks: a delivery was dropped after its attempts");
        self.dropped(id, key, ATTEMPTS).await
    }

    /// Counts the delivery and records its end.
    #[tracing::instrument(skip_all, name = "webhooks.sender::delivered", err(Debug, level = "debug"))]
    async fn delivered(&self, id: &str, key: &str, attempt: i64) -> Result<(), BackendError> {
        crate::metrics::finished("delivered");
        self.marks.delivered(id, key, attempt).await
    }

    /// Counts the delivery as dropped and records its end.
    #[tracing::instrument(skip_all, name = "webhooks.sender::dropped", err(Debug, level = "debug"))]
    async fn dropped(&self, id: &str, key: &str, attempt: i64) -> Result<(), BackendError> {
        crate::metrics::finished("dropped");
        self.marks.dropped(id, key, attempt).await
    }
}

#[cfg(test)]
mod tests;
