use shared::ApiError;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::filter_fn;

use super::*;
use crate::telemetry::operation::{OperationLayer, wanted};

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
