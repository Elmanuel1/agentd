//! One model call with its retries, as the caller, its metrics and its span
//! see it. A test process of its own: the instruments bind once to the
//! process's meter provider, and the model list installs once.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use engine::model::retry::Retry;
use engine::model::{
    Limits, ModelClient, ModelError, ModelRequest, ModelResponse, ModelRouter, NativeModelClient,
    ProviderConfig,
};
use opentelemetry::KeyValue;
use opentelemetry::trace::TracerProvider;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData, ResourceMetrics};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::{InMemorySpanExporter, SdkTracerProvider};
use sessions::events::ModelUsage;
use shared::prices::reads;
use tracing_subscriber::layer::SubscriberExt;

const NOVA: &str = "bedrock/amazon.nova-pro-v1:0";

/// Throttled `failures` times, then answers.
struct Throttled {
    calls: AtomicU32,
    failures: u32,
}

impl Throttled {
    fn router(failures: u32) -> (ModelRouter, Arc<Self>) {
        let client = Arc::new(Self { calls: AtomicU32::new(0), failures });
        let router = ModelRouter::from_config(&ProviderConfig::default()).unwrap();
        let served: Arc<dyn ModelClient> = client.clone();
        (router.with_bedrock(served), client)
    }
}

impl NativeModelClient for Throttled {
    async fn complete(&self, _: ModelRequest) -> Result<ModelResponse, ModelError> {
        if self.calls.fetch_add(1, Ordering::SeqCst) < self.failures {
            return Err(ModelError::retryable("ThrottlingException", "slow"));
        }
        let usage = ModelUsage { input_tokens: 1_000, output_tokens: 100, ..ModelUsage::default() };
        Ok(ModelResponse { usage, ..ModelResponse::text("ok") })
    }

    async fn limits(&self, _: &str) -> Result<Limits, ModelError> {
        Err(ModelError::fatal("no_window", "none"))
    }
}

fn request(budgeted: bool) -> ModelRequest {
    ModelRequest { model: NOVA.into(), budgeted, ..ModelRequest::default() }
}

/// The value of counter `name` whose attributes hold every one of `with`.
fn counted(exported: &[ResourceMetrics], name: &str, with: &[KeyValue]) -> u64 {
    let metrics = exported.last().unwrap().scope_metrics().flat_map(|s| s.metrics());
    let points = metrics.filter(|m| m.name() == name).map(|m| match m.data() {
        AggregatedMetrics::U64(MetricData::Sum(sum)) => sum
            .data_points()
            .filter(|p| with.iter().all(|w| p.attributes().any(|a| a == w)))
            .map(|p| p.value())
            .sum::<u64>(),
        other => panic!("{name}: {other:?}"),
    });
    points.sum()
}

/// The samples of histogram `name` whose attributes hold every one of `with`,
/// and whether any of them has an `error.type`.
fn sampled(exported: &[ResourceMetrics], name: &str, with: &[KeyValue]) -> (u64, bool) {
    let metrics = exported.last().unwrap().scope_metrics().flat_map(|s| s.metrics());
    let mut found = (0, false);
    for metric in metrics.filter(|m| m.name() == name) {
        let AggregatedMetrics::F64(MetricData::Histogram(histogram)) = metric.data() else {
            panic!("{name}")
        };
        for point in histogram.data_points() {
            if with.iter().all(|w| point.attributes().any(|a| a == w)) {
                found.0 += point.count();
                found.1 |= point.attributes().any(|a| a.key.as_str() == "error.type");
            }
        }
    }
    found
}

#[tokio::test(start_paused = true)]
async fn e15_e40_e51_e70_a_call_with_its_retries_is_one_call_whose_failed_attempts_are_counted() {
    let metric_out = InMemoryMetricExporter::default();
    let meters =
        SdkMeterProvider::builder().with_reader(PeriodicReader::builder(metric_out.clone()).build()).build();
    opentelemetry::global::set_meter_provider(meters.clone());
    let span_out = InMemorySpanExporter::default();
    let tracers = SdkTracerProvider::builder().with_simple_exporter(span_out.clone()).build();
    let layer = tracing_opentelemetry::layer().with_tracer(tracers.tracer("test"));
    let guard = tracing::subscriber::set_default(tracing_subscriber::registry().with(layer));

    let (router, client) = Throttled::router(2);
    Retry::default().call(&router, request(false)).await.unwrap();
    drop(guard);
    assert_eq!(client.calls.load(Ordering::SeqCst), 3);
    let spans = span_out.get_finished_spans().unwrap();
    assert_eq!(spans.len(), 1, "one span for the call, not one per attempt");
    assert!(!spans[0].attributes.iter().any(|kv| kv.key.as_str() == "error.type"));
    meters.force_flush().unwrap();
    let exported = metric_out.get_finished_metrics().unwrap();
    let bedrock = KeyValue::new("gen_ai.provider.name", "aws.bedrock");
    let throttled = KeyValue::new("error.type", "ThrottlingException");
    let failed = [bedrock.clone(), throttled, KeyValue::new("class", "retryable")];
    assert_eq!(counted(&exported, "agentd.model.attempt_errors", &failed), 2, "E70");
    assert_eq!(sampled(&exported, "gen_ai.client.inference.duration", &[bedrock]), (1, false), "E51");
    let provider = [KeyValue::new("provider", "bedrock"), KeyValue::new("outcome", "ok")];
    assert_eq!(sampled(&exported, "agentd.loop.model_call_duration", &provider).0, 1, "E15");

    // E40: a budgeted call waits, uncalled, until the list that prices it is read.
    let (router, client) = Throttled::router(0);
    reads::ended(Duration::from_secs(60));
    let installs = async {
        tokio::time::sleep(Duration::from_secs(30)).await;
        assert_eq!(client.calls.load(Ordering::SeqCst), 0, "no list prices the model yet");
        test_support::install_prices();
    };
    let retry = Retry::default();
    let (answer, ()) = tokio::join!(retry.call(&router, request(true)), installs);
    assert!(answer.unwrap().cost.is_some_and(|cost| cost > 0.0));
    assert_eq!(client.calls.load(Ordering::SeqCst), 1);
}
