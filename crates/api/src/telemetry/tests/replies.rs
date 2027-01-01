use std::time::Duration;

use engine::model::retry::Retry;
use engine::model::{Limits, ModelError, ModelRequest, ModelResponse, NativeModelClient};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::filter_fn;

use super::*;
use crate::telemetry::{on_spans, span_layer};

const REPLY: &str = "what the model said";

/// Answers with a reply agentd cannot read.
struct Unreadable;

impl NativeModelClient for Unreadable {
    async fn complete(&self, _: ModelRequest) -> Result<ModelResponse, ModelError> {
        Err(ModelError::fatal("parse_error", "expected value").about(REPLY))
    }
    async fn limits(&self, _: &str, _: Duration) -> Result<Limits, ModelError> {
        Err(ModelError::fatal("no_window", "none"))
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_model_s_reply_is_in_the_log_and_on_no_span() {
    let _on = test_support::spans_on();
    let out = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder().with_simple_exporter(out.clone()).build();
    let layer = span_layer(provider.tracer("t")).with_filter(filter_fn(on_spans));
    let logs = super::super::redaction_tests::Captured::default();
    let written = logs.clone();
    let fmt = tracing_subscriber::fmt::layer().with_writer(move || written.clone());
    let subscriber = tracing_subscriber::registry().with(fmt).with(layer);
    let _guard = tracing::subscriber::set_default(subscriber);
    let request = ModelRequest { model: "claude-haiku-4-5".into(), ..ModelRequest::default() };
    Retry::default().call(&Unreadable, request).await.unwrap_err();
    tracing::info_span!("other").in_scope(|| tracing::warn!("another line"));
    provider.force_flush().unwrap();
    let spans = out.get_finished_spans().unwrap();
    assert!(logs.text().contains(REPLY));
    assert_eq!(spans.len(), 3, "the model call's, its try's and the other: {spans:?}");
    assert!(spans.iter().all(|s| s.events.is_empty()), "no line is on a span: {spans:?}");
    assert!(!format!("{spans:?}").contains(REPLY));
}
