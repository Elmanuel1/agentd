//! `agentd.webhook.deliveries`: every delivery that finished, by outcome
//! (`delivered` within its attempts, or `dropped`), the webhook SLO's events.

use std::sync::LazyLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::Counter;

static DELIVERIES: LazyLock<Counter<u64>> = LazyLock::new(|| {
    opentelemetry::global::meter("agentd")
        .u64_counter("agentd.webhook.deliveries")
        .with_description("Webhook deliveries that finished, by outcome")
        .build()
});

/// Both outcomes at 0, so the first delivery of each after a restart is an
/// increase Prometheus can see.
pub(crate) fn prime() {
    for outcome in ["delivered", "dropped"] {
        DELIVERIES.add(0, &[KeyValue::new("outcome", outcome)]);
    }
}

pub(crate) fn finished(outcome: &'static str) {
    DELIVERIES.add(1, &[KeyValue::new("outcome", outcome)]);
}
