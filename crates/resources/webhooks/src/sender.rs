//! Sending a delivery: the change feed hands each new `webhook_deliveries`
//! row here, and its first attempt runs then. A delivery not answered 2xx is
//! sent again twice, about 31 s apart, on a task of its own so the feed keeps
//! moving, each attempt signed anew with its own `webhook-timestamp` and the
//! same `webhook-id`, then dropped (H-3). The first attempt is delivered at
//! least once; a replica that stops during the retries leaves the row with
//! neither `delivered_at` nor `dropped_at`.

use shared::ports::BoxFuture;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use shared::ports::changes::{Change, ChangeOp, NativeChangeHandler, Source};
use shared::{BackendError, Timestamp};

use super::endpoints::Webhooks;
use super::sign::sign;

/// The attempts a delivery gets.
const ATTEMPTS: i64 = 3;
/// How long one attempt may take.
const TIMEOUT: Duration = Duration::from_secs(10);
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
    http: reqwest::Client,
    webhooks: Arc<Webhooks>,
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
    /// A sender to `webhooks`' endpoints, recording each end in `marks`,
    /// attempts `spacing` apart (live: about 31 s).
    pub fn new(
        webhooks: Arc<Webhooks>,
        marks: Arc<dyn DeliveryMarks>,
        spacing: Duration,
    ) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent("Claude-Platform")
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        crate::metrics::prime();
        Ok(Self { http, webhooks, marks, spacing, retrying: Arc::new(tokio::sync::Semaphore::new(RETRYING)) })
    }

    #[tracing::instrument(skip_all, name = "webhooks.sender::attempt")]
    async fn attempt(&self, id: &str, url: &str, body: &str, secret: &super::SigningSecret) -> bool {
        let ts = Timestamp::now().as_datetime().timestamp();
        let sent = self
            .http
            .post(url)
            .header("content-type", "application/json")
            .header("webhook-id", id)
            .header("webhook-timestamp", ts.to_string())
            .header("webhook-signature", sign(secret, id, ts, body))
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
    /// An endpoint no longer configured drops the delivery.
    #[tracing::instrument(skip_all, name = "webhooks.sender::handle", err(Debug, level = "debug"))]
    async fn handle(&self, change: &Change) -> Result<(), BackendError> {
        let Some(row) = change.after.as_ref().filter(|_| change.op == ChangeOp::Insert) else {
            return Ok(());
        };
        let field = |k: &str| row.get(k).and_then(Value::as_str).unwrap_or_default();
        let (id, key, url, body) =
            (field("webhook_id"), field("endpoint_key"), field("endpoint_url"), field("body"));
        let Some(endpoint) = self.webhooks.endpoint(key) else {
            crate::metrics::finished("dropped");
            return self.marks.dropped(id, key, 0).await;
        };
        if self.attempt(id, url, body, &endpoint.secret).await {
            crate::metrics::finished("delivered");
            return self.marks.delivered(id, key, 1).await;
        }
        let (me, delivery) = (self.clone(), [id, key, url, body].map(str::to_owned));
        let secret = endpoint.secret.clone();
        shared::task::spawn(async move {
            let Ok(_held) = me.retrying.clone().acquire_owned().await else { return };
            let [id, key, url, body] = delivery;
            let outcome = me.retry(&id, &key, &url, &body, &secret).await;
            if let Err(e) = outcome {
                tracing::warn!(webhook_id = %id, error = %e, "webhooks: a delivery's end could not be recorded");
            }
        });
        Ok(())
    }
}

impl WebhookSender {
    /// The attempts after the first, `spacing` apart, then the delivery's end.
    #[tracing::instrument(skip_all, name = "webhooks.sender::retry", err(Debug, level = "debug"))]
    async fn retry(
        &self,
        id: &str,
        key: &str,
        url: &str,
        body: &str,
        secret: &super::SigningSecret,
    ) -> Result<(), BackendError> {
        for attempt in 2..=ATTEMPTS {
            tokio::time::sleep(self.spacing).await;
            if self.attempt(id, url, body, secret).await {
                crate::metrics::finished("delivered");
                return self.marks.delivered(id, key, attempt).await;
            }
        }
        tracing::info!(webhook_id = %id, endpoint = %key, "webhooks: a delivery was dropped after its attempts");
        crate::metrics::finished("dropped");
        self.marks.dropped(id, key, ATTEMPTS).await
    }
}

#[cfg(test)]
mod tests;
