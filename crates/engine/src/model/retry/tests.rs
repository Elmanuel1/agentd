use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

const NOVA: &str = "bedrock/amazon.nova-pro-v1:0";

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

    async fn limits(&self, _: &str, _: Duration) -> Result<Limits, ModelError> {
        Err(ModelError::fatal("no_window", "none"))
    }
}

async fn call(client: &Flaky) -> (Result<ModelResponse, ModelError>, Duration) {
    let started = Instant::now();
    let request = ModelRequest { model: NOVA.into(), ..ModelRequest::default() };
    let answer = Retry::default().call(client, request).await;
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
async fn a_wait_too_long_for_the_clock_fails_at_once() {
    let throttled = ModelError::retryable("429", "slow").wait(Some(Duration::MAX));
    let (answer, took) = call(&Flaky::new(9, Some(throttled))).await;
    assert_eq!((answer.unwrap_err().kind.as_str(), took), ("429", Duration::ZERO));
}

#[tokio::test(start_paused = true)]
async fn e59_a_call_past_the_deadline_is_a_timeout_and_is_not_retried() {
    let client = Flaky::new(0, None);
    let (lines, _guard) = test_support::LogLines::capture();
    let (answer, took) = call(&client).await;
    assert_eq!(answer.unwrap_err().kind, "timeout");
    assert_eq!((client.calls.load(Ordering::SeqCst), took), (1, Duration::from_secs(600)));
    let logged = lines.holding("the step's deadline cancelled a model call");
    assert_eq!(logged.len(), 1);
    let logged = ["level", "model", "api", "code", "class"].map(|f| logged[0][f].as_str().unwrap());
    assert_eq!(logged, ["WARN", NOVA, "converse", "timeout", "retryable"]);
}

#[tokio::test(start_paused = true)]
async fn every_failed_attempt_is_one_line_with_the_whole_error() {
    const MODEL: &str = "claude-haiku-4-5";
    let long = format!("500: {}", "x".repeat(5_000));
    for (error, attempts, level) in [
        (ModelError::retryable("500", long).wait(Some(Duration::from_secs(1))), 5, "WARN"),
        (ModelError::fatal("400", "400: bad"), 1, "INFO"),
        (ModelError::retryable("parse_error", "expected value").about("<html>"), 5, "WARN"),
        (ModelError::fatal("401", "401: no key"), 1, "ERROR"),
    ] {
        let (lines, _guard) = test_support::LogLines::capture();
        let request = ModelRequest { model: MODEL.into(), ..ModelRequest::default() };
        let client = Flaky::new(9, Some(error.clone()));
        Retry::default().call(&client, request).await.unwrap_err();
        let logged = lines.holding("loop: a model call failed");
        assert_eq!(logged.len(), attempts, "{logged:?}");
        for line in logged {
            let fields =
                ["level", "model", "api", "code", "class", "error"].map(|f| line[f].as_str().unwrap());
            let said = [level, MODEL, "messages", &error.kind, error.class.as_str(), &error.for_log()];
            assert_eq!(fields, said);
            assert_eq!(line["wait_ms"].as_u64(), error.after.map(millis));
        }
    }
}

#[tokio::test(start_paused = true)]
async fn an_error_its_client_logged_is_not_logged_again_and_a_failed_limits_read_is() {
    let (lines, _guard) = test_support::LogLines::capture();
    let logged = ModelError { logged: true, ..ModelError::fatal("ValidationException", "no") };
    assert!(call(&Flaky::new(9, Some(logged))).await.0.is_err());
    assert!(lines.holding("loop: a model call failed").is_empty());
    Retry::default().limits(&Flaky::new(0, None), NOVA).await.unwrap_err();
    assert!(lines.holding("loop: a model call failed").is_empty(), "no model was called");
    let line = lines.holding("loop: a read of the model's limits failed").remove(0);
    assert_eq!((line["code"].as_str(), line["error"].as_str()), (Some("no_window"), Some("none")));
}

#[tokio::test(start_paused = true)]
async fn a_fatal_error_is_not_retried() {
    let client = Flaky::new(9, Some(ModelError::fatal("ValidationException", "no")));
    assert!(call(&client).await.0.is_err());
    assert_eq!(client.calls.load(Ordering::SeqCst), 1);
}
