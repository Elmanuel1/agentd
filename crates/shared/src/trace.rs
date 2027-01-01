//! W3C trace context on agentd's outbound HTTP calls, and how an operation that returns no error says it failed.

use opentelemetry::propagation::Injector;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use tracing_opentelemetry::OpenTelemetrySpanExt;

/// The `traceparent` header for the current span, so the receiver can join
/// agentd's trace. Empty when no propagator is installed.
pub fn headers() -> HeaderMap {
    let mut headers = HeaderMap::new();
    let context = tracing::Span::current().context();
    opentelemetry::global::get_text_map_propagator(|p| {
        p.inject_context(&context, &mut Headers(&mut headers))
    });
    headers
}

/// Ends the current operation as `error`, for one that returns no `Err`. Telemetry reads an event whose one
/// field is `error`, as `#[instrument(err)]` writes it; `kind` is never a message.
pub fn failed(kind: &'static str) {
    tracing::debug!(error = kind);
}

/// Takes `traceparent` alone: a `tracestate` can hold a caller's text.
struct Headers<'a>(&'a mut HeaderMap);

impl Injector for Headers<'_> {
    fn set(&mut self, key: &str, value: String) {
        if key != "traceparent" {
            return;
        }
        if let (Ok(name), Ok(value)) = (HeaderName::from_bytes(key.as_bytes()), HeaderValue::from_str(&value))
        {
            self.0.insert(name, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use opentelemetry::trace::{TraceContextExt, TracerProvider};
    use opentelemetry_sdk::propagation::TraceContextPropagator;
    use opentelemetry_sdk::trace::SdkTracerProvider;
    use tracing_subscriber::layer::SubscriberExt;

    use super::*;

    #[test]
    fn a_call_carries_its_span_s_trace_and_none_without_a_span() {
        opentelemetry::global::set_text_map_propagator(TraceContextPropagator::new());
        let provider = SdkTracerProvider::builder().build();
        let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("test"));
        tracing::subscriber::with_default(tracing_subscriber::registry().with(layer), || {
            assert!(headers().get("traceparent").is_none());
            let span = tracing::info_span!("engine.step");
            let _entered = span.enter();
            let trace = span.context().span().span_context().trace_id().to_string();
            let sent = headers();
            assert_eq!(sent["traceparent"].to_str().unwrap().split('-').nth(1), Some(trace.as_str()));
        });
    }

    #[test]
    fn a_caller_s_tracestate_is_not_sent_on() {
        let mut sent = HeaderMap::new();
        let mut headers = Headers(&mut sent);
        headers.set("traceparent", "00-1-2-01".into());
        headers.set("tracestate", "vendor=text".into());
        assert_eq!(sent.keys().map(HeaderName::as_str).collect::<Vec<_>>(), ["traceparent"]);
    }
}
