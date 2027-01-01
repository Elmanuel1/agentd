//! Every delivery that ends is counted once, by its outcome. The counter is the process's, so this file holds one test.

#![allow(clippy::unwrap_used, clippy::panic, clippy::indexing_slicing)]

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use opentelemetry::KeyValue;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::json;
use shared::BackendError;
use shared::net::Guard;
use shared::ports::changes::{Change, ChangeHandler, ChangeOp};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use webhooks::{
    Endpoint, EndpointCache, NativeDeliveryMarks, NativeWebhookEndpointsStore, NewSecret, StoreError,
    WebhookEndpoint, WebhookSender,
};

/// One endpoint, `a` of org_1, at this URL.
struct One(String);

impl NativeWebhookEndpointsStore for One {
    async fn create(&self, _: &WebhookEndpoint, _: &NewSecret) -> Result<(), StoreError> {
        Ok(())
    }
    async fn list(&self, _: &str) -> Result<Vec<WebhookEndpoint>, StoreError> {
        Ok(Vec::new())
    }
    async fn get(&self, _: &str, id: &str) -> Result<WebhookEndpoint, StoreError> {
        Err(StoreError::NotFound(id.to_owned()))
    }
    async fn set_enabled(&self, _: &str, _: &str, _: bool) -> Result<(), StoreError> {
        Ok(())
    }
    async fn delete(&self, _: &str, _: &str) -> Result<(), StoreError> {
        Ok(())
    }
    async fn sending_one(&self, id: &str) -> Result<Option<Endpoint>, StoreError> {
        Ok((id == "a").then(|| Endpoint {
            key: "a".into(),
            organization_id: "org_1".into(),
            url: self.0.clone(),
            secrets: Vec::new(),
        }))
    }
}

/// Hears each end; the first one of `whe_unsaved` cannot be recorded, and a delivery's later ones are not its first.
struct Ends(UnboundedSender<&'static str>, AtomicBool, Mutex<HashSet<String>>);

impl Ends {
    fn first(&self, id: &str, end: &'static str) -> Result<bool, BackendError> {
        self.0.send(end).map_err(BackendError::new)?;
        Ok(self.2.lock().unwrap().insert(id.to_owned()))
    }
}

impl NativeDeliveryMarks for Ends {
    async fn delivered(&self, id: &str, _: &str, _: i64) -> Result<bool, BackendError> {
        if id == "whe_unsaved" && !self.1.swap(true, Ordering::SeqCst) {
            return Err(BackendError::new(std::io::Error::other("down")));
        }
        self.first(id, "delivered")
    }
    async fn dropped(&self, id: &str, _: &str, _: i64) -> Result<bool, BackendError> {
        self.first(id, "dropped")
    }
}

fn change(id: &str, endpoint: &str) -> Change {
    let body = r#"{"type":"event","data":{"organization_id":"org_1"}}"#;
    Change {
        table: "webhook_deliveries".into(),
        op: ChangeOp::Insert,
        position: None,
        before: None,
        after: Some(json!({"webhook_id": id, "endpoint_key": endpoint, "body": body})),
    }
}

fn counted(meters: &SdkMeterProvider, out: &InMemoryMetricExporter, outcome: &'static str) -> Option<u64> {
    meters.force_flush().unwrap();
    let label = KeyValue::new("outcome", outcome);
    let exported = out.get_finished_metrics().unwrap();
    let mut metrics = exported.last()?.scope_metrics().flat_map(|s| s.metrics());
    let AggregatedMetrics::U64(MetricData::Sum(sum)) =
        metrics.find(|m| m.name() == "agentd.webhook.deliveries")?.data()
    else {
        panic!("not a counter");
    };
    sum.data_points().find(|p| p.attributes().any(|a| *a == label)).map(|p| p.value())
}

#[tokio::test]
async fn each_delivery_that_ends_is_counted_once_by_its_outcome() {
    let out = InMemoryMetricExporter::default();
    let meters =
        SdkMeterProvider::builder().with_reader(PeriodicReader::builder(out.clone()).build()).build();
    opentelemetry::global::set_meter_provider(meters.clone());
    let answers = post(|h: HeaderMap| async move {
        if h["webhook-id"] == "whe_refused" { StatusCode::UNAUTHORIZED } else { StatusCode::OK }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(
        async move { axum::serve(listener, axum::Router::new().route("/hook", answers)).await.ok() },
    );
    let (ends, mut ended) = unbounded_channel();
    let cache = EndpointCache::new(Arc::new(One(format!("http://{addr}/hook"))), Duration::from_secs(300));
    let guard = Guard::allowing(vec![addr]);
    let sender = WebhookSender::new(
        cache,
        Arc::new(Ends(ends, AtomicBool::new(false), Mutex::default())),
        guard,
        Duration::from_millis(10),
    );
    let counts = || (counted(&meters, &out, "delivered"), counted(&meters, &out, "dropped"));
    assert_eq!(counts(), (Some(0), Some(0)), "both start at 0");

    sender.handle(&change("whe_ok", "a")).await.unwrap();
    assert_eq!(ended.recv().await, Some("delivered"));
    assert_eq!(counts(), (Some(1), Some(0)));

    sender.handle(&change("whe_ok", "a")).await.unwrap();
    assert_eq!(ended.recv().await, Some("delivered"));
    assert_eq!(counts(), (Some(1), Some(0)), "a row handed over again ends no second time");

    sender.handle(&change("whe_unsaved", "a")).await.unwrap_err();
    assert_eq!(counts(), (Some(1), Some(0)), "the feed hands it over again, so it has not ended");
    sender.handle(&change("whe_unsaved", "a")).await.unwrap();
    assert_eq!(ended.recv().await, Some("delivered"));
    assert_eq!(counts(), (Some(2), Some(0)));

    sender.handle(&change("whe_refused", "a")).await.unwrap();
    assert_eq!(ended.recv().await, Some("dropped"));
    assert_eq!(counts(), (Some(2), Some(1)), "three refused attempts are one dropped delivery");

    sender.handle(&change("whe_gone", "gone")).await.unwrap();
    assert_eq!(ended.recv().await, Some("dropped"));
    assert_eq!(counts(), (Some(2), Some(2)));
}
