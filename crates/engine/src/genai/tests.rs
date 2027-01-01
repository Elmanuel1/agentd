use opentelemetry::trace::{SpanKind, Status, TracerProvider};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use sessions::events::ModelUsage;
use tracing_subscriber::layer::SubscriberExt;

use super::*;

/// The one span `run` leaves.
fn exported(run: impl FnOnce()) -> SpanData {
    let _on = test_support::spans_on();
    let exporter = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder().with_simple_exporter(exporter.clone()).build();
    let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
    tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), run);
    let mut spans = exporter.get_finished_spans().unwrap();
    assert_eq!(spans.len(), 1);
    spans.remove(0)
}

fn attribute(span: &SpanData, name: &str) -> Option<String> {
    span.attributes.iter().find(|kv| kv.key.as_str() == name).map(|kv| kv.value.to_string())
}

#[test]
fn a_call_is_one_client_span_named_for_its_model_with_its_tokens_and_no_content() {
    let usage = ModelUsage {
        input_tokens: 10,
        cache_read_input_tokens: 20,
        cache_creation_input_tokens: 30,
        output_tokens: 7,
    };
    let reply =
        ModelResponse { usage, finish: Some("end_turn".into()), ..ModelResponse::text("CANARY-7f3a") };
    let span = exported(|| Call::start("bedrock/amazon.nova-pro-v1:0").end(&Ok(reply)));
    assert_eq!(span.name, "chat amazon.nova-pro-v1:0");
    assert_eq!(span.span_kind, SpanKind::Client);
    let is = |name: &str, value: &str| assert_eq!(attribute(&span, name).as_deref(), Some(value), "{name}");
    is("gen_ai.operation.name", "chat");
    is("gen_ai.provider.name", "aws.bedrock");
    is("gen_ai.request.model", "amazon.nova-pro-v1:0");
    is("gen_ai.usage.input_tokens", "60");
    is("gen_ai.usage.output_tokens", "7");
    assert!(attribute(&span, "gen_ai.response.finish_reasons").unwrap().contains("end_turn"));
    assert_eq!(attribute(&span, "error.type"), None);
    assert!(!format!("{span:?}").contains("CANARY"), "E27");
}

#[test]
fn a_failed_call_names_its_last_error_and_a_dropped_one_is_cancelled() {
    let error = ModelError::retryable("ThrottlingException", "slow");
    let failed = exported(|| Call::start("claude-opus-5-5").end(&Err(error)));
    assert_eq!(attribute(&failed, "error.type").as_deref(), Some("ThrottlingException"));
    assert_eq!(attribute(&failed, "gen_ai.provider.name").as_deref(), Some("anthropic"));
    assert_eq!(failed.status, Status::error("ThrottlingException"));
    let dropped = exported(|| drop(Call::start("openrouter/openai/gpt-6-luna")));
    assert_eq!(attribute(&dropped, "error.type").as_deref(), Some("cancelled"), "E144");
    assert_eq!(dropped.status, Status::Unset, "agentd did as it was asked");
}
