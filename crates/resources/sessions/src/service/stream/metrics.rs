//! The live streams' signals (`docs/operations.md` names each with its
//! threshold): how often a tail reads what it missed, and how long an event
//! takes from its commit to its send.

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram, Meter};
use shared::Timestamp;

/// Where a tail read what it missed.
#[derive(Debug, Clone, Copy)]
pub(super) enum Source {
    /// The live stream's history.
    History,
    /// The log.
    Postgres,
}

#[derive(Debug, Clone)]
pub(super) struct StreamMetrics {
    fills: Counter<u64>,
    delivery_lag: Histogram<f64>,
}

impl StreamMetrics {
    pub(super) fn new(meter: &Meter) -> Self {
        Self {
            fills: meter
                .u64_counter("agentd.stream.fills")
                .with_description("Reads of what a stream's tail missed, by source")
                .build(),
            delivery_lag: meter
                .f64_histogram("agentd.stream.delivery_lag")
                .with_unit("s")
                .with_boundaries(vec![0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0])
                .with_description("Time from an event's commit to its send on a stream")
                .build(),
        }
    }

    pub(super) fn filled(&self, source: Source) {
        let source = match source {
            Source::History => "history",
            Source::Postgres => "postgres",
        };
        self.fills.add(1, &[KeyValue::new("source", source)]);
    }

    /// An event committed at `committed_at` was sent now.
    pub(super) fn delivered(&self, committed_at: Timestamp) {
        let lag = Timestamp::now().as_datetime().signed_duration_since(committed_at.as_datetime());
        let micros = lag.num_microseconds().unwrap_or(i64::MAX).max(0);
        self.delivery_lag.record(micros as f64 / 1e6, &[]);
    }
}
