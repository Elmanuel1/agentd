//! `agentd.operation.duration`: one histogram sample for every operation span
//! when it closes. An operation span is named `<area>.<module>::<fn>`; the
//! metric is labelled by area and outcome only, so the function and any id
//! stay in the trace.

use std::time::Instant;

use opentelemetry::KeyValue;
use opentelemetry::metrics::Histogram;
use tracing::span::{Attributes, Id};
use tracing::{Event, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

/// Edges at the SLO latency thresholds (0.1 s, 0.5 s, 1 s, 5 s).
const SECONDS: [f64; 12] = [0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0];

/// Boundary spans with metrics of their own.
const BOUNDARIES: [&str; 3] = ["http.", "db.", "port."];

pub(crate) struct OperationLayer {
    duration: Histogram<f64>,
}

struct Started {
    at: Instant,
    failed: bool,
}

impl OperationLayer {
    pub(crate) fn new() -> Self {
        let duration = opentelemetry::global::meter("agentd")
            .f64_histogram("agentd.operation.duration")
            .with_unit("s")
            .with_description("Time each operation took, by area and outcome")
            .with_boundaries(SECONDS.to_vec())
            .build();
        Self { duration }
    }
}

/// Whether a span is an operation: named `<area>.<rest>` and not a boundary.
pub(crate) fn is_operation(name: &str) -> bool {
    name.contains('.') && !BOUNDARIES.iter().any(|b| name.starts_with(b))
}

/// The area of an operation span: its name up to the last dot.
pub(crate) fn area(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(area, _)| area)
}

/// An `#[instrument(err)]` failure is an event with an `error` field.
pub(crate) fn wanted(m: &tracing::Metadata<'_>) -> bool {
    m.is_span() || m.fields().field("error").is_some()
}

impl<S> Layer<S> for OperationLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        if !is_operation(attrs.metadata().name()) {
            return;
        }
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(Started { at: Instant::now(), failed: false });
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        if event.metadata().fields().field("error").is_none() {
            return;
        }
        if let Some(span) = ctx.event_span(event)
            && let Some(started) = span.extensions_mut().get_mut::<Started>()
        {
            started.failed = true;
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else { return };
        let Some(started) = span.extensions_mut().remove::<Started>() else { return };
        let outcome = if started.failed { "error" } else { "ok" };
        self.duration.record(
            started.at.elapsed().as_secs_f64(),
            &[KeyValue::new("agentd.area", area(span.name()).to_owned()), KeyValue::new("outcome", outcome)],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_are_not_operations() {
        assert!(!is_operation("http.request"));
        assert!(!is_operation("db.statement"));
        assert!(!is_operation("port.operation"));
        assert!(!is_operation("plain"));
        assert!(is_operation("sessions.service::create"));
        assert!(is_operation("engine.step"));
    }

    #[test]
    fn area_is_the_name_up_to_the_last_dot() {
        assert_eq!(area("sessions.service::create"), "sessions");
        assert_eq!(area("store.postgres.load::run"), "store.postgres");
        assert_eq!(area("engine.step"), "engine");
    }
}
