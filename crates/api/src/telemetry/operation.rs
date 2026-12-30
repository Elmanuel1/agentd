//! `agentd.operation.duration`: one histogram sample for every operation span
//! when it closes. An operation span is named `<area>.<module>::<fn>`; the
//! metric is labelled by area and outcome only, so the function and any id
//! stay in the trace. Outcome is `ok`, `rejected` (the caller's request was
//! refused: a 4xx, a missing or existing resource) or `error` (agentd or a
//! dependency failed).

use std::time::Instant;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Histogram, Meter};
use tracing::field::{Field, Visit};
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
    outcome: &'static str,
}

impl OperationLayer {
    pub(crate) fn new(meter: &Meter) -> Self {
        let duration = meter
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

/// The outcome an `#[instrument(err)]` error records: `rejected` for a refusal
/// the caller can fix, `error` for anything else.
pub(crate) fn classify(error: &str) -> &'static str {
    let rejected = error.contains("status: 4")
        || ["NotFound", "AlreadyExists", "Exists(", "Conflict"].iter().any(|v| error.starts_with(v));
    if rejected { "rejected" } else { "error" }
}

/// The `error` field of an event, as its `Debug` text.
#[derive(Default)]
struct ErrorText(Option<String>);

impl Visit for ErrorText {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "error" {
            self.0 = Some(format!("{value:?}"));
        }
    }
}

/// Spans, and the event of an `#[instrument(err)]` function that returned an error: its one field is `error`.
/// A log line about an error that was handled has a message too.
pub(crate) fn wanted(m: &tracing::Metadata<'_>) -> bool {
    m.is_span() || (m.fields().len() == 1 && m.fields().field("error").is_some())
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
            span.extensions_mut().insert(Started { at: Instant::now(), outcome: "ok" });
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let mut text = ErrorText::default();
        event.record(&mut text);
        if let Some(span) = ctx.event_span(event)
            && let Some(started) = span.extensions_mut().get_mut::<Started>()
        {
            started.outcome = classify(text.0.as_deref().unwrap_or_default());
        }
    }

    fn on_close(&self, id: Id, ctx: Context<'_, S>) {
        let Some(span) = ctx.span(&id) else { return };
        let Some(started) = span.extensions_mut().remove::<Started>() else { return };
        self.duration.record(
            started.at.elapsed().as_secs_f64(),
            &[
                KeyValue::new("agentd.area", area(span.name()).to_owned()),
                KeyValue::new("outcome", started.outcome),
            ],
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
    fn caller_refusals_are_rejected_not_errors() {
        assert_eq!(
            classify("ApiError { status: 404, error_type: NotFoundError, message: \"x\" }"),
            "rejected"
        );
        assert_eq!(classify("ApiError { status: 409, error_type: InvalidRequestError }"), "rejected");
        assert_eq!(classify("NotFound"), "rejected");
        assert_eq!(classify("NotFound(\"org_x\")"), "rejected");
        assert_eq!(classify("ApiError { status: 500, error_type: ApiError }"), "error");
        assert_eq!(classify("ApiError { status: 529, error_type: OverloadedError }"), "error");
        assert_eq!(classify("Backend(BackendError(\"connection reset\"))"), "error");
    }

    #[test]
    fn area_is_the_name_up_to_the_last_dot() {
        assert_eq!(area("sessions.service::create"), "sessions");
        assert_eq!(area("user.profiles.service::get"), "user.profiles");
        assert_eq!(area("engine.step"), "engine");
    }
}
