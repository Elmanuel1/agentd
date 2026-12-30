//! A delivery's later attempts, and how it ends.

use shared::BackendError;

use super::{ATTEMPTS, WebhookSender};
use crate::metrics;

/// How a delivery ended, after this many attempts.
#[derive(Debug, Clone, Copy)]
pub(super) enum End {
    Delivered(i64),
    Dropped(i64),
}

impl End {
    fn outcome(self) -> &'static str {
        match self {
            Self::Delivered(_) => "delivered",
            Self::Dropped(_) => "dropped",
        }
    }
}

impl WebhookSender {
    /// Records the end, then counts it: the feed hands a row whose end could
    /// not be recorded over again, and that try is the one to count.
    pub(super) async fn ended(&self, id: &str, key: &str, end: End) -> Result<(), BackendError> {
        self.record(id, key, end).await?;
        metrics::finished(end.outcome());
        Ok(())
    }

    #[tracing::instrument(skip_all, name = "webhooks.sender::retry::record", err(Debug, level = "debug"))]
    async fn record(&self, id: &str, key: &str, end: End) -> Result<(), BackendError> {
        match end {
            End::Delivered(attempt) => self.marks.delivered(id, key, attempt).await,
            End::Dropped(attempt) => self.marks.dropped(id, key, attempt).await,
        }
    }

    /// The later attempts, on a task of their own. The feed has already moved
    /// past the row, so the end counts even when it cannot be recorded.
    pub(super) fn retry_later(self, id: String, key: String, body: String) {
        shared::task::detach(async move {
            let Ok(_held) = self.retrying.clone().acquire_owned().await else { return };
            let end = self.retry(&id, &key, &body).await;
            metrics::finished(end.outcome());
            if let Err(e) = self.record(&id, &key, end).await {
                tracing::warn!(webhook_id = %id, error = %e, "webhooks: a delivery's end could not be recorded");
            }
        });
    }

    /// The attempts after the first, `spacing` apart, each to the endpoint as
    /// it is then. An endpoint that cannot be read counts as a failed attempt
    /// rather than ending the retries with no mark.
    async fn retry(&self, id: &str, key: &str, body: &str) -> End {
        for attempt in 2..=ATTEMPTS {
            tokio::time::sleep(self.spacing).await;
            let endpoint = match self.current(id, key, body).await {
                Ok(Some(endpoint)) => endpoint,
                Ok(None) => return End::Dropped(attempt - 1),
                Err(e) => {
                    tracing::warn!(webhook_id = %id, endpoint = %key, attempt, error = %e,
                        "webhooks: the endpoint could not be read; the attempt counts as failed");
                    continue;
                }
            };
            if self.attempt(id, &endpoint, body).await {
                return End::Delivered(attempt);
            }
        }
        tracing::info!(webhook_id = %id, endpoint = %key, "webhooks: a delivery was dropped after its attempts");
        End::Dropped(ATTEMPTS)
    }
}
