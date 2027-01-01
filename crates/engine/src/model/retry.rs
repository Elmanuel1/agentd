//! The one retry layer (M-2): a call that fails with 408, 409, 429, 5xx or a
//! transport error is tried again with exponential backoff and full jitter,
//! never sooner than the provider's `retry-after`, up to the attempts and
//! inside the step's deadline.

use std::future::Future;
use std::time::Duration;

use rand::RngExt;
use shared::route::route;
use tokio::time::Instant;
use tracing::Instrument;

use super::{ErrorClass, Limits, ModelClient, ModelError, ModelRequest, ModelResponse};
use crate::genai::Call;

/// `error.type` of a call the step's deadline cancelled.
const TIMEOUT: &str = "timeout";

/// How long one read of a model's limits may take.
pub(super) const LIMITS_READ: Duration = Duration::from_secs(30);

/// What an attempt was for, in its failure's log line.
const CALL: &str = "a model call";
pub(crate) const LIMITS: &str = "a read of the model's limits";

/// The errors an operator must act on: a key, an account or a setting.
const OPERATOR: [&str; 5] = ["401", "402", "403", "not_configured", "unknown_provider"];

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
            log_failed(CALL, &req.model, e);
        };
        let tries = self.attempts(|left| attempt(left, client.complete(req.clone())), failed);
        let answer = tries.instrument(call.span()).await;
        let outcome = if answer.is_ok() { "ok" } else { "error" };
        let provider = route(&req.model).map_or("unknown", |r| r.name());
        crate::metrics::model_call(provider, started.elapsed().as_secs_f64(), outcome);
        call.end(&answer);
        answer
    }

    /// `model`'s limits, read with the same retries as a call, so a
    /// transient failure of the provider's model list does not fail a turn.
    pub async fn limits(&self, client: &dyn ModelClient, model: &str) -> Result<Limits, ModelError> {
        // A read ends by itself first, inside its span; only a wait for a list is cut here.
        let read = |left: Duration| within(left.max(LIMITS_READ * 2), client.limits(model));
        self.attempts(read, |e| log_failed(LIMITS, model, e)).await
    }

    /// Try until an answer, a fatal error, or the last try; `failed` hears
    /// of each try that failed.
    async fn attempts<T, F, Fut>(&self, try_once: F, failed: impl Fn(&ModelError)) -> Result<T, ModelError>
    where
        F: Fn(Duration) -> Fut,
        Fut: Future<Output = Result<T, ModelError>>,
    {
        let end = Instant::now() + self.deadline;
        let mut backoff = self.first;
        let mut tried = 0;
        loop {
            tried += 1;
            let left = end.saturating_duration_since(Instant::now());
            let error = match try_once(left).await {
                Ok(response) => return Ok(response),
                Err(e) => e,
            };
            failed(&error);
            let jitter = Duration::from_millis(rand::rng().random_range(0..=millis(backoff)));
            let wait = jitter.max(error.after.unwrap_or_default());
            let last = tried >= self.attempts || wait >= end.saturating_duration_since(Instant::now());
            if error.class == ErrorClass::Fatal || last {
                return Err(error);
            }
            tokio::time::sleep(wait).await;
            backoff = backoff.saturating_mul(2);
        }
    }
}

/// One try at a model call. The step's deadline cuts it inside its span, which then says it failed.
#[tracing::instrument(skip_all, name = "engine.model::retry::attempt", err(Debug, level = "debug"))]
async fn attempt(
    left: Duration,
    reply: impl Future<Output = Result<ModelResponse, ModelError>>,
) -> Result<ModelResponse, ModelError> {
    within(left, reply).await
}

async fn within<T>(
    left: Duration,
    answer: impl Future<Output = Result<T, ModelError>>,
) -> Result<T, ModelError> {
    let late = |_| Err(ModelError::retryable(TIMEOUT, "the step's deadline passed"));
    tokio::time::timeout(left, answer).await.unwrap_or_else(late)
}

/// One line for a failed attempt at `what`, whole, unless the provider's client left one. It can hold the
/// model's reply.
pub(crate) fn log_failed(what: &str, model: &str, e: &ModelError) {
    if e.logged {
        return;
    }
    let api = route(model).map_or("none", |r| r.api(model));
    let (code, class, wait_ms) = (e.kind.as_str(), e.class.as_str(), e.after.map(millis));
    if code == TIMEOUT {
        tracing::warn!(model, api, code, class, "loop: the step's deadline cancelled {what}");
        return;
    }
    macro_rules! line {
        ($level:ident) => {
            tracing::$level!(model, api, code, class, wait_ms, error = e.for_log(), "loop: {what} failed")
        };
    }
    match (OPERATOR.contains(&code), e.class) {
        (true, _) => line!(error),
        (false, ErrorClass::Retryable) => line!(warn),
        (false, ErrorClass::Fatal) => line!(info),
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests;
