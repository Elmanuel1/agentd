//! `agentd.net.refused` counts each refused connection by path and organization, and an allowed one not at all.
//! A binary of its own: the counter is taken from the global meter provider once per process.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use opentelemetry_sdk::error::OTelSdkResult;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData, ResourceMetrics};
use opentelemetry_sdk::metrics::exporter::PushMetricExporter;
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider, Temporality};
use shared::net::{Caller, Guard, Path};

/// Each `agentd.net.refused` data point of the last export, as (path, organization, count), sorted.
#[derive(Debug, Clone, Default)]
struct Refusals(Arc<Mutex<Vec<(String, String, u64)>>>);

impl PushMetricExporter for Refusals {
    async fn export(&self, rm: &ResourceMetrics) -> OTelSdkResult {
        let mut counts = Vec::new();
        for metric in
            rm.scope_metrics().flat_map(|s| s.metrics()).filter(|m| m.name() == "agentd.net.refused")
        {
            let AggregatedMetrics::U64(MetricData::Sum(sum)) = metric.data() else { panic!("{metric:?}") };
            for point in sum.data_points() {
                let label = |key: &str| {
                    point
                        .attributes()
                        .find(|kv| kv.key.as_str() == key)
                        .map(|kv| kv.value.to_string())
                        .unwrap_or_default()
                };
                counts.push((label("path"), label("organization"), point.value()));
            }
        }
        counts.sort();
        *self.0.lock().unwrap() = counts;
        Ok(())
    }
    fn force_flush(&self) -> OTelSdkResult {
        Ok(())
    }
    fn shutdown_with_timeout(&self, _: Duration) -> OTelSdkResult {
        Ok(())
    }
    fn temporality(&self) -> Temporality {
        Temporality::Cumulative
    }
}

fn caller(path: Path, organization: &str) -> Caller {
    Caller {
        path,
        organization: organization.into(),
        workspace: String::new(),
        resource: "webhook endpoint whep_1".into(),
        api_key: None,
    }
}

#[tokio::test]
async fn each_refused_connection_is_counted_by_path_and_organization_and_an_allowed_one_is_not() {
    let refusals = Refusals::default();
    let provider =
        SdkMeterProvider::builder().with_reader(PeriodicReader::builder(refusals.clone()).build()).build();
    opentelemetry::global::set_meter_provider(provider.clone());
    let url: reqwest::Url = "https://127.0.0.1:9/hook".parse().unwrap();
    let second = Duration::from_secs(1);
    for (path, org) in [
        (Path::Webhook, "org_a"),
        (Path::Webhook, "org_a"),
        (Path::Webhook, "org_b"),
        (Path::McpCall, "org_a"),
    ] {
        assert!(Guard::default().client(&url, second, &caller(path, org)).await.is_err());
    }
    let allowed = Guard::allowing(vec!["127.0.0.1:9".parse().unwrap()]);
    assert!(allowed.client(&url, second, &caller(Path::Webhook, "org_c")).await.is_ok());
    let expected = [("mcp_call", "org_a", 1), ("webhook", "org_a", 2), ("webhook", "org_b", 1)]
        .map(|(p, o, n)| (p.to_owned(), o.to_owned(), n));
    provider.force_flush().unwrap();
    assert_eq!(*refusals.0.lock().unwrap(), expected);
}
