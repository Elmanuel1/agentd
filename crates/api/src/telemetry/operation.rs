//! `agentd.operation.duration`: one histogram sample for every operation span
//! when it closes. An operation span is named `<area>.<module>::<fn>`; the
//! metric is labelled by area and outcome only, so the function and any id
//! stay in the trace. Outcome is `ok`, `rejected` (the caller's request was
//! refused: a 4xx, a missing or existing resource) or `error` (agentd or a
//! dependency failed), which alone marks the span as failed.

use std::sync::OnceLock;
use std::time::Instant;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Histogram, Meter};
use opentelemetry::trace::{Status, TraceContextExt};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id};
use tracing::{Dispatch, Event, Level, Subscriber, dispatcher::WeakDispatch};
use tracing_opentelemetry::get_otel_context;
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::{LookupSpan, SpanRef};

use self::classify::classify;

mod classify;

/// Seconds, from a memory read to an agent step's longest model call.
const SECONDS: [f64; 17] =
    [0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0];

/// Boundary spans with metrics of their own.
const BOUNDARIES: [&str; 3] = ["http.", "db.", "port."];

pub(crate) struct OperationLayer {
    duration: Histogram<f64>,
    /// The subscriber this layer is part of, through which it reaches a span's trace.
    subscriber: OnceLock<WeakDispatch>,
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
        Self { duration, subscriber: OnceLock::new() }
    }

    /// Keep `outcome` for an operation's span, and mark the span when it failed.
    fn ended<S>(&self, span: &SpanRef<'_, S>, outcome: &'static str)
    where
        S: Subscriber + for<'a> LookupSpan<'a>,
    {
        // The lock on the extensions ends here: reaching the span's trace takes it again.
        let operation = span.extensions_mut().get_mut::<Started>().map(|s| s.outcome = outcome).is_some();
        if operation
            && outcome == "error"
            && let Some(subscriber) = self.subscriber.get().and_then(WeakDispatch::upgrade)
            && let Some(trace) = get_otel_context(&span.id(), &subscriber)
        {
            trace.span().set_status(Status::error(""));
        }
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

/// Spans down to `info`, and the event of an `#[instrument(err)]` function that returned an error: its one
/// field is `error`. A log line about an error that was handled has a message too. The AWS SDK's own spans,
/// `S3.GetObject` and the like, are `debug`.
pub(crate) fn wanted(m: &tracing::Metadata<'_>) -> bool {
    (m.is_span() && *m.level() <= Level::INFO)
        || (m.fields().len() == 1 && m.fields().field("error").is_some())
}

impl<S> Layer<S> for OperationLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_register_dispatch(&self, subscriber: &Dispatch) {
        let _ = self.subscriber.set(subscriber.downgrade());
    }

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
        let outcome = classify(text.0.as_deref().unwrap_or_default());
        if let Some(span) = ctx.event_span(event) {
            self.ended(&span, outcome);
        }
    }

    /// A panic leaves no error event: it shows only as the span is left.
    fn on_exit(&self, id: &Id, ctx: Context<'_, S>) {
        if std::thread::panicking()
            && let Some(span) = ctx.span(id)
        {
            self.ended(&span, "error");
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
    fn area_is_the_name_up_to_the_last_dot() {
        assert_eq!(area("sessions.service::create"), "sessions");
        assert_eq!(area("user.profiles.service::get"), "user.profiles");
        assert_eq!(area("engine.step"), "engine");
    }
}
