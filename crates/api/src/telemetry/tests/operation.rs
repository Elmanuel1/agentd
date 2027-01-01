use std::time::Duration;

use engine::model::retry::Retry;
use engine::model::{
    Limits, ModelError, ModelRequest, ModelResponse, ModelRouter, NativeModelClient, ProviderConfig,
};
use opentelemetry::trace::Status;
use opentelemetry_sdk::trace::SpanData;
use shared::ApiError;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::filter_fn;

use super::*;
use crate::telemetry::db::statement_failed;
use crate::telemetry::operation::{OperationLayer, wanted};
use crate::telemetry::{on_spans, span_layer};

#[tracing::instrument(skip_all, name = "sessions.service::create", err(Debug, level = "debug"))]
fn create(error: Option<ApiError>) -> Result<(), ApiError> {
    error.map_or(Ok(()), Err)
}

/// Meets an error, logs it, and succeeds.
#[tracing::instrument(skip_all, name = "engine.mcp::client::request", err(Debug, level = "debug"))]
fn recovers() -> Result<(), ApiError> {
    tracing::warn!(error = "overloaded", "a try failed");
    Ok(())
}

#[tracing::instrument(skip_all, name = "sessions.service::create", err(Debug, level = "debug"))]
async fn crashes() -> Result<(), ApiError> {
    assert!(std::hint::black_box(false), "a bug");
    Ok(())
}

#[tokio::test]
async fn an_operation_that_panics_failed() {
    let t = traced();
    assert!(tokio::spawn(crashes()).await.unwrap_err().is_panic());
    let samples = t.h.histogram("agentd.operation.duration");
    assert_eq!(samples.len(), 1);
    assert_eq!(attr(&samples[0].0, "outcome"), Some(&Value::from("error")));
    assert_eq!(t.spans()[0].status, Status::error(""));
}

#[test]
fn an_operation_that_recovers_from_an_error_is_ok() {
    let h = harness();
    let layer = OperationLayer::new(&h.meters.meter("test")).with_filter(filter_fn(wanted));
    tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || recovers().unwrap());
    let samples = h.histogram("agentd.operation.duration");
    assert_eq!(samples.len(), 1);
    assert_eq!(attr(&samples[0].0, "outcome"), Some(&Value::from("ok")));
}

#[test]
fn an_operation_is_one_sample_by_area_and_outcome() {
    let h = harness();
    let layer = OperationLayer::new(&h.meters.meter("test")).with_filter(filter_fn(wanted));
    tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || {
        create(None).unwrap();
        create(Some(ApiError::not_found("gone"))).unwrap_err();
        create(Some(ApiError::internal("broken"))).unwrap_err();
        tracing::info_span!("db.statement").in_scope(|| {});
        tracing::debug_span!("S3.GetObject").in_scope(|| {});
    });
    let mut samples: Vec<(String, u64)> = h
        .histogram("agentd.operation.duration")
        .into_iter()
        .map(|(attrs, count)| {
            assert_eq!(attrs.len(), 2, "area and outcome only: {attrs:?}");
            assert_eq!(attr(&attrs, "agentd.area"), Some(&Value::from("sessions")));
            (attr(&attrs, "outcome").unwrap().to_string(), count)
        })
        .collect();
    samples.sort();
    assert_eq!(samples, [("error".to_owned(), 1), ("ok".to_owned(), 1), ("rejected".to_owned(), 1)]);
}

/// Traces and times operations as agentd does.
pub(super) struct Traced {
    out: InMemorySpanExporter,
    pub(super) h: Harness,
    _guard: tracing::subscriber::DefaultGuard,
}

pub(super) fn traced() -> Traced {
    let h = harness();
    let out = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder().with_simple_exporter(out.clone()).build();
    let spans = span_layer(provider.tracer("t")).with_filter(filter_fn(on_spans));
    let operations = OperationLayer::new(&h.meters.meter("test")).with_filter(filter_fn(wanted));
    let subscriber = tracing_subscriber::registry().with(spans.and_then(operations).boxed());
    Traced { out, h, _guard: tracing::subscriber::set_default(subscriber) }
}

impl Traced {
    pub(super) fn spans(&self) -> Vec<SpanData> {
        self.out.get_finished_spans().unwrap()
    }
}

#[test]
fn only_an_operation_that_failed_marks_its_span_and_no_error_text_is_on_one() {
    let t = traced();
    create(None).unwrap();
    create(Some(ApiError::not_found("the caller's text"))).unwrap_err();
    recovers().unwrap();
    create(Some(ApiError::internal("the store's text"))).unwrap_err();
    let spans = t.spans();
    let statuses: Vec<&Status> = spans.iter().map(|s| &s.status).collect();
    assert_eq!(statuses, [&Status::Unset, &Status::Unset, &Status::Unset, &Status::error("")]);
    assert!(spans.iter().all(|s| s.events.is_empty()), "{spans:?}");
    assert!(!format!("{spans:?}").contains("'s text"), "{spans:?}");
}

#[test]
fn an_operation_that_returns_no_error_reports_its_own() {
    let t = traced();
    tracing::info_span!("engine.step").in_scope(|| shared::trace::failed("step_failed"));
    assert_eq!(t.spans()[0].status, Status::error(""));
    let samples = t.h.histogram("agentd.operation.duration");
    assert_eq!(attr(&samples[0].0, "outcome"), Some(&Value::from("error")));
}

#[test]
fn a_statement_that_failed_marks_its_span_and_a_refused_one_does_not() {
    use diesel::result::{DatabaseErrorKind, Error};
    let t = traced();
    let unique = Error::DatabaseError(DatabaseErrorKind::UniqueViolation, Box::new("taken".to_owned()));
    for error in [unique, Error::RollbackTransaction] {
        tracing::info_span!("db.statement").in_scope(|| statement_failed("INSERT", &error));
    }
    let statuses: Vec<Status> = t.spans().into_iter().map(|s| s.status).collect();
    assert_eq!(statuses, [Status::Unset, Status::error("")]);
}

/// Never answers.
struct Silent;

impl NativeModelClient for Silent {
    async fn complete(&self, _: ModelRequest) -> Result<ModelResponse, ModelError> {
        std::future::pending().await
    }
    async fn limits(&self, _: &str, _: Duration) -> Result<Limits, ModelError> {
        std::future::pending().await
    }
}

#[tokio::test(start_paused = true)]
async fn a_model_call_cut_by_its_deadline_failed() {
    let t = traced();
    let request = ModelRequest { model: "claude-haiku-4-5".into(), ..ModelRequest::default() };
    Retry::default().call(&Silent, request).await.unwrap_err();
    let samples = t.h.histogram("agentd.operation.duration");
    assert_eq!(samples.len(), 1);
    assert_eq!(attr(&samples[0].0, "agentd.area"), Some(&Value::from("engine")));
    assert_eq!(attr(&samples[0].0, "outcome"), Some(&Value::from("error")));
}

#[tokio::test(start_paused = true)]
async fn an_operation_its_caller_left_is_ok_and_its_spans_are_not_marked() {
    let t = traced();
    let request = ModelRequest { model: "claude-haiku-4-5".into(), ..ModelRequest::default() };
    let left = tokio::time::timeout(Duration::from_secs(1), Retry::default().call(&Silent, request)).await;
    assert!(left.is_err(), "the caller left first");
    let statuses: Vec<Status> = t.spans().into_iter().map(|s| s.status).collect();
    assert_eq!(statuses, [Status::Unset, Status::Unset], "the try's and the call's");
    let samples = t.h.histogram("agentd.operation.duration");
    assert_eq!(samples.len(), 1);
    assert_eq!(attr(&samples[0].0, "outcome"), Some(&Value::from("ok")));
}

#[tokio::test(start_paused = true)]
async fn a_read_of_a_model_s_limits_cut_by_the_step_s_deadline_failed() {
    let t = traced();
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", silent.local_addr().unwrap());
    let providers = ProviderConfig { anthropic: Some(("k".into(), url)), ..ProviderConfig::default() };
    let router = ModelRouter::from_config(&providers).unwrap();
    let retry = Retry { deadline: Duration::from_secs(1), ..Retry::default() };
    let started = tokio::time::Instant::now();
    let late = retry.limits(&router, "claude-haiku-4-5").await.unwrap_err();
    assert_eq!((late.kind.as_str(), started.elapsed().as_secs()), ("timeout", 1));
    let samples = t.h.histogram("agentd.operation.duration");
    assert_eq!(samples.len(), 1);
    assert_eq!(attr(&samples[0].0, "outcome"), Some(&Value::from("error")));
}
