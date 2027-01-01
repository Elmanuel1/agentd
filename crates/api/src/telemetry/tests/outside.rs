//! Calls to outside services: each sends its span's trace, and a refusal is the operation's failure.

use std::time::Duration;

use axum::http::HeaderMap;
use axum::routing::post;
use opentelemetry::trace::{SpanId, Status};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use parking_lot::Mutex;
use serde_json::json;
use shared::BackendError;
use shared::net::{Caller, Guard, Path};
use shared::ports::changes::{Change, ChangeHandler, ChangeOp};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tracing::Instrument;
use vaults::validate::{McpProbe, Probed};
use webhooks::{
    Endpoint, EndpointCache, NativeDeliveryMarks, NativeWebhookEndpointsStore, NewSecret, StoreError,
    WebhookEndpoint, WebhookSender,
};

use super::operation::{Traced, traced};
use super::*;

/// A service that refuses every call, and the `traceparent` of each.
async fn refusing() -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
    opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
    let heard = Arc::new(Mutex::new(Vec::new()));
    let hears = heard.clone();
    let answer = post(move |h: HeaderMap| async move {
        hears.lock().push(h["traceparent"].to_str().unwrap().to_owned());
        StatusCode::UNAUTHORIZED
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, Router::new().route("/", answer)).await.ok() });
    (addr, heard)
}

fn caller(path: Path) -> Caller {
    Caller {
        path,
        organization: "org_1".into(),
        workspace: "wrkspc_1".into(),
        resource: "a test".into(),
        api_key: None,
    }
}

/// The `calls` made from the span `name` each sent it, marked it failed, and count as failed in `area`.
fn failed(t: &Traced, heard: &Mutex<Vec<String>>, name: &str, area: &'static str, calls: usize) {
    let spans: Vec<_> = t.spans().into_iter().filter(|s| s.name == name).collect();
    assert_eq!(spans.len(), calls, "{spans:?}");
    assert!(spans.iter().all(|s| s.status == Status::error("")), "{spans:?}");
    let sent = spans.iter().map(|s| {
        let of = &s.span_context;
        format!("00-{}-{}-01", of.trace_id(), of.span_id())
    });
    assert_eq!(*heard.lock(), sent.collect::<Vec<_>>());
    let samples = t.h.histogram("agentd.operation.duration");
    let errors: u64 = samples
        .iter()
        .filter(|(a, _)| attr(a, "agentd.area") == Some(&Value::from(area)))
        .filter(|(a, _)| attr(a, "outcome") == Some(&Value::from("error")))
        .map(|(_, n)| n)
        .sum();
    assert_eq!(errors, u64::try_from(calls).unwrap());
}

#[tokio::test]
async fn a_probe_an_mcp_server_refuses_failed_and_sent_its_trace() {
    let (addr, heard) = refusing().await;
    let t = traced();
    let probe = engine::mcp::Probe::new(Guard::allowing(vec![addr]), Duration::from_secs(5));
    let probed = probe.initialize(&format!("http://{addr}/"), "token", &caller(Path::McpValidate)).await;
    assert!(matches!(probed, Probed::Refused(_)));
    failed(&t, &heard, "engine.mcp::probe::initialize", "engine", 1);
}

#[tokio::test]
async fn a_token_request_the_endpoint_refuses_failed_and_sent_its_trace() {
    let (addr, heard) = refusing().await;
    let t = traced();
    let refresh = json!({"token_endpoint": format!("http://{addr}/"), "refresh_token": "r"});
    let refresh = serde_json::from_value(refresh).unwrap();
    let guard = Guard::allowing(vec![addr]);
    vaults::refresh::request_token(&guard, &refresh, &caller(Path::TokenRefresh)).await;
    failed(&t, &heard, "vaults.refresh::request_token", "vaults", 1);
}

/// One endpoint, at this URL.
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
        let (organization_id, url) = ("org_1".to_owned(), self.0.clone());
        Ok(Some(Endpoint { key: id.to_owned(), organization_id, url, secrets: Vec::new() }))
    }
}

/// Hears a delivery's end.
struct Ends(UnboundedSender<&'static str>);

impl NativeDeliveryMarks for Ends {
    async fn delivered(&self, _: &str, _: &str, _: i64) -> Result<bool, BackendError> {
        self.0.send("delivered").map_err(BackendError::new).map(|()| true)
    }
    async fn dropped(&self, _: &str, _: &str, _: i64) -> Result<bool, BackendError> {
        self.0.send("dropped").map_err(BackendError::new).map(|()| true)
    }
}

#[tokio::test]
async fn each_attempt_a_webhook_endpoint_refuses_failed_and_a_retry_is_a_trace_of_its_own() {
    let (addr, heard) = refusing().await;
    let t = traced();
    let (ends, mut ended) = unbounded_channel();
    let cache = EndpointCache::new(Arc::new(One(format!("http://{addr}/"))), Duration::from_secs(300));
    let guard = Guard::allowing(vec![addr]);
    let sender = WebhookSender::new(cache, Arc::new(Ends(ends)), guard, Duration::from_millis(1));
    let body = r#"{"type":"event","data":{"organization_id":"org_1"}}"#;
    let delivery = Change {
        table: "webhook_deliveries".into(),
        op: ChangeOp::Insert,
        position: None,
        before: None,
        after: Some(json!({"webhook_id": "whe_1", "endpoint_key": "a", "body": body})),
    };
    let feed = tracing::info_span!("feed");
    sender.handle(&delivery).instrument(feed).await.unwrap();
    assert_eq!(ended.recv().await, Some("dropped"));
    failed(&t, &heard, "webhooks.sender::attempt", "webhooks", 3);
    let attempts: Vec<_> = t.spans().into_iter().filter(|s| s.name == "webhooks.sender::attempt").collect();
    let roots: Vec<bool> = attempts.iter().map(|s| s.parent_span_id == SpanId::INVALID).collect();
    assert_eq!(roots, [false, true, true], "the retries outlive the feed's handover");
}
