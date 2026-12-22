//! The one retry layer (M-2): a call that fails with 408, 409, 429, 5xx or a
//! transport error is tried again with exponential backoff and full jitter,
//! never sooner than the provider's `retry-after`, up to the attempts and
//! inside the step's deadline.

use std::time::Duration;

use rand::RngExt;
use shared::route::route;
use tokio::time::Instant;
use tracing::Instrument;

use super::{ErrorClass, Limits, ModelClient, ModelError, ModelRequest, ModelResponse};
use crate::genai::Call;

/// `error.type` of a call the step's deadline cancelled.
const TIMEOUT: &str = "timeout";

/// How a step retries its model call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retry {
    /// Tries in all (`AGENTD_MODEL_ATTEMPTS`).
    pub attempts: u32,
    /// The first backoff, doubled each try.
    pub first: Duration,
    /// The step's deadline for the call and its retries.
    pub deadline: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self { attempts: 5, first: Duration::from_secs(2), deadline: Duration::from_secs(600) }
    }
}

impl Retry {
    /// Call `client` until it answers, fails for good, or runs out of tries
    /// or time.
    pub async fn call(
        &self,
        client: &dyn ModelClient,
        req: ModelRequest,
    ) -> Result<ModelResponse, ModelError> {
        let started = Instant::now();
        let call = Call::start(&req.model);
        let failed = |e: &ModelError| {
            call.attempt_failed(e);
            if e.kind == TIMEOUT {
                let api = route(&req.model).map_or("none", |r| r.api(&req.model));
                tracing::warn!(model = %req.model, api, "loop: the step's deadline cancelled a model call");
            }
        };
        let answer = self.attempts(|| client.complete(req.clone()), failed).instrument(call.span()).await;
        let outcome = if answer.is_ok() { "ok" } else { "error" };
        let provider = route(&req.model).map_or("unknown", |r| r.name());
        crate::metrics::model_call(provider, started.elapsed().as_secs_f64(), outcome);
        call.end(&answer);
        answer
    }

    /// `model`'s limits, read with the same retries as a call, so a
    /// transient failure of the provider's model list does not fail a turn.
    pub async fn limits(&self, client: &dyn ModelClient, model: &str) -> Result<Limits, ModelError> {
        self.attempts(|| client.limits(model), |_| {}).await
    }

    /// Try until an answer, a fatal error, or the last try; `failed` hears
    /// of each try that failed.
    async fn attempts<T, F, Fut>(&self, try_once: F, failed: impl Fn(&ModelError)) -> Result<T, ModelError>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<T, ModelError>>,
    {
        let end = Instant::now() + self.deadline;
        let mut backoff = self.first;
        let mut tried = 0;
        loop {
            tried += 1;
            let left = end.saturating_duration_since(Instant::now());
            let late = || Err(ModelError::retryable(TIMEOUT, "the step's deadline passed"));
            let error = match tokio::time::timeout(left, try_once()).await.unwrap_or_else(|_| late()) {
                Ok(response) => return Ok(response),
                Err(e) => e,
            };
            failed(&error);
            let jitter = Duration::from_millis(rand::rng().random_range(0..=millis(backoff)));
            let wait = jitter.max(error.after.unwrap_or_default());
            let last = tried >= self.attempts || Instant::now() + wait >= end;
            if error.class == ErrorClass::Fatal || last {
                return Err(error);
            }
            tokio::time::sleep(wait).await;
            backoff = backoff.saturating_mul(2);
        }
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
