use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// Fails `failures` times with `error`, then answers; `None` never answers.
struct Flaky {
    calls: AtomicU32,
    failures: u32,
    error: Option<ModelError>,
}

impl Flaky {
    fn new(failures: u32, error: Option<ModelError>) -> Self {
        Self { calls: AtomicU32::new(0), failures, error }
    }
}

impl crate::model::NativeModelClient for Flaky {
    async fn complete(&self, _: ModelRequest) -> Result<ModelResponse, ModelError> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        match &self.error {
            None => std::future::pending().await,
            Some(e) if call < self.failures => Err(e.clone()),
            Some(_) => Ok(ModelResponse::text("ok")),
        }
    }

    async fn limits(&self, _: &str) -> Result<Limits, ModelError> {
        Err(ModelError::fatal("no_window", "none"))
    }
}

async fn call(client: &Flaky) -> (Result<ModelResponse, ModelError>, Duration) {
    let started = Instant::now();
    let answer = Retry::default().call(client, ModelRequest::default()).await;
    (answer, started.elapsed())
}

#[tokio::test(start_paused = true)]
async fn e41_e72_a_wait_until_the_next_read_outlasts_it() {
    let unread = ModelError::retryable("unpriced", "unread").wait(Some(Duration::from_secs(60)));
    let (answer, took) = call(&Flaky::new(1, Some(unread))).await;
    assert!(answer.is_ok() && took >= Duration::from_secs(60), "{took:?}");
}

#[tokio::test(start_paused = true)]
async fn e50_a_wait_past_the_deadline_fails_at_once() {
    let throttled = ModelError::retryable("ThrottlingException", "slow").wait(Some(Duration::from_secs(700)));
    let client = Flaky::new(9, Some(throttled));
    let (answer, took) = call(&client).await;
    assert_eq!(answer.unwrap_err().kind, "ThrottlingException");
    assert_eq!((client.calls.load(Ordering::SeqCst), took), (1, Duration::ZERO));
}

#[tokio::test(start_paused = true)]
async fn e59_a_call_past_the_deadline_is_a_timeout_and_is_not_retried() {
    let client = Flaky::new(0, None);
    let (answer, took) = call(&client).await;
    assert_eq!(answer.unwrap_err().kind, "timeout");
    assert_eq!((client.calls.load(Ordering::SeqCst), took), (1, Duration::from_secs(600)));
}

#[tokio::test(start_paused = true)]
async fn a_fatal_error_is_not_retried() {
    let client = Flaky::new(9, Some(ModelError::fatal("ValidationException", "no")));
    assert!(call(&client).await.0.is_err());
    assert_eq!(client.calls.load(Ordering::SeqCst), 1);
}
