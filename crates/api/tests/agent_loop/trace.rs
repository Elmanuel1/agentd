//! What the loop's telemetry says of its steps and turns.

use std::collections::HashSet;

use axum::http::StatusCode;
use opentelemetry::trace::{SpanId, TracerProvider as _};
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider, SpanData};
use serde_json::json;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;

use super::common::Rig;
use super::context_full::METRICS;
use super::{Say, Scripted, events_until, message, on_loop, send, session};

fn attribute(span: &SpanData, name: &str) -> Option<String> {
    span.attributes.iter().find(|kv| kv.key.as_str() == name).map(|kv| kv.value.to_string())
}

#[tokio::test]
async fn each_step_is_a_trace_of_its_own_that_names_its_session_and_thread() {
    let Some(rig) = Rig::new().await else { return };
    let _on = test_support::spans_on();
    let out = InMemorySpanExporter::default();
    let provider = SdkTracerProvider::builder().with_simple_exporter(out.clone()).build();
    let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
    let subscriber = tracing_subscriber::registry().with(layer.with_filter(LevelFilter::INFO));
    let _guard = tracing::subscriber::set_default(subscriber);
    let (app, _worker) = on_loop(&rig, Scripted::new(vec![Say::Text("ok")])).await;
    let id = session(&app, &rig.environment("cloud").await, json!([])).await;
    let (st, sent) = send(&app, &id, message("hi")).await;
    assert_eq!(st, StatusCode::OK, "{sent}");
    events_until(&app, &id, "session.status_idle", 1).await;

    let mut steps = out.get_finished_spans().unwrap();
    steps.retain(|s| s.name == "engine.step" && attribute(s, "session.id").as_deref() == Some(&id));
    assert!(steps.len() >= 2, "the session's step and its thread's: {steps:?}");
    assert!(steps.iter().all(|s| s.parent_span_id == SpanId::INVALID), "{steps:?}");
    let traces: HashSet<_> = steps.iter().map(|s| s.span_context.trace_id()).collect();
    assert_eq!(traces.len(), steps.len(), "no two steps share a trace");
    assert!(steps.iter().all(|s| attribute(s, "step.attempt").is_some()), "{steps:?}");
    let threads: Vec<String> = steps.iter().filter_map(|s| attribute(s, "thread.id")).collect();
    assert!(threads.iter().any(|t| t.starts_with("sthr_")), "{threads:?}");
}

#[tokio::test]
async fn each_way_a_turn_ends_is_counted_from_the_loop_s_start() {
    let Some(rig) = Rig::new().await else { return };
    let (_app, _worker) = on_loop(&rig, Scripted::new(Vec::new())).await;
    let (meters, out) = &*METRICS;
    meters.force_flush().unwrap();
    let exported = out.get_finished_metrics().unwrap();
    let metrics = exported.last().unwrap().scope_metrics().flat_map(|s| s.metrics());
    let reasons: HashSet<String> = metrics
        .filter(|m| m.name() == "agentd.loop.turns")
        .flat_map(|m| match m.data() {
            AggregatedMetrics::U64(MetricData::Sum(sum)) => {
                sum.data_points().flat_map(|p| p.attributes().map(|kv| kv.value.to_string())).collect()
            }
            _ => Vec::new(),
        })
        .collect();
    let all = ["budget_reached", "end_turn", "requires_action", "retries_exhausted"];
    assert_eq!(reasons, all.map(str::to_owned).into());
}
