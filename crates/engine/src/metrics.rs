//! The loop's signals, exported over OTLP with the rest of agentd's metrics
//! (`docs/operations.md` names each with its threshold): how long a due step
//! waits for a worker, how long model calls take, how turns end, the events
//! steps read and append, compactions, and MCP calls.

use std::sync::OnceLock;

use opentelemetry::KeyValue;
use opentelemetry::metrics::{Counter, Histogram};
use sessions::events::{Event, EventPayload, SessionEvent, StopReason};
use sessions::types::ThreadId;

/// Seconds, from a step's start to the longest model call; the SDK's defaults are sized for
/// milliseconds.
const SECONDS: [f64; 16] =
    [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0, 120.0, 300.0, 600.0];

struct Instruments {
    step_wait: Histogram<f64>,
    model_call: Histogram<f64>,
    turns: Counter<u64>,
    events_read: Histogram<u64>,
    events_appended: Counter<u64>,
    compactions: Counter<u64>,
    mcp_calls: Counter<u64>,
}

fn instruments() -> &'static Instruments {
    static ONCE: OnceLock<Instruments> = OnceLock::new();
    ONCE.get_or_init(|| {
        let m = opentelemetry::global::meter("agentd");
        Instruments {
            step_wait: m
                .f64_histogram("agentd.loop.step_wait")
                .with_unit("s")
                .with_boundaries(SECONDS.to_vec())
                .with_description("Time a due step waited before a worker claimed it")
                .build(),
            model_call: m
                .f64_histogram("agentd.loop.model_call_duration")
                .with_unit("s")
                .with_boundaries(SECONDS.to_vec())
                .with_description("One model call, its retries included")
                .build(),
            turns: m
                .u64_counter("agentd.loop.turns")
                .with_description("Threads' turns ended, by stop reason")
                .build(),
            events_read: m
                .u64_histogram("agentd.loop.events_read")
                .with_boundaries(vec![1.0, 10.0, 100.0, 1_000.0, 10_000.0])
                .with_description("Events one step read from its session's log")
                .build(),
            events_appended: m
                .u64_counter("agentd.loop.events_appended")
                .with_description("Events steps appended")
                .build(),
            compactions: m
                .u64_counter("agentd.loop.compactions")
                .with_description("Compactions, by outcome, mode and reason")
                .build(),
            mcp_calls: m
                .u64_counter("agentd.loop.mcp_calls")
                .with_description("MCP tool calls, by outcome")
                .build(),
        }
    })
}

/// Every stop reason at 0, so the first turn of each after a restart is an
/// increase Prometheus can see.
pub(crate) fn prime() {
    for why in ["end_turn", "requires_action", "retries_exhausted", "budget_reached"] {
        instruments().turns.add(0, &[KeyValue::new("stop_reason", why)]);
    }
}

/// A claim that waited `ms` past its due time.
pub(crate) fn claimed(ms: i64) {
    instruments().step_wait.record(f64::from(u32::try_from(ms.max(0)).unwrap_or(u32::MAX)) / 1000.0, &[]);
}

/// A model call to `provider` that took `seconds` and ended `outcome`.
pub(crate) fn model_call(provider: &'static str, seconds: f64, outcome: &'static str) {
    let attrs = [KeyValue::new("provider", provider), KeyValue::new("outcome", outcome)];
    instruments().model_call.record(seconds, &attrs);
}

/// A step read `n` events.
pub(crate) fn read(n: usize) {
    instruments().events_read.record(u64::try_from(n).unwrap_or(u64::MAX), &[]);
}

/// A step's write landed `events`, ending the turns of the threads `ended`.
pub(crate) fn appended(events: &[Event], ended: &[ThreadId]) {
    let i = instruments();
    i.events_appended.add(u64::try_from(events.len()).unwrap_or(u64::MAX), &[]);
    for why in stops(events, ended) {
        i.turns.add(1, &[KeyValue::new("stop_reason", why)]);
    }
}

/// Why each of the threads `ended` stopped, as its idle in `events` says.
fn stops<'a>(events: &'a [Event], ended: &'a [ThreadId]) -> impl Iterator<Item = &'static str> + 'a {
    events.iter().filter_map(|e| match &e.payload {
        EventPayload::Session(SessionEvent::ThreadStatusIdle { stop_reason, .. })
            if e.session_thread_id.as_ref().is_some_and(|t| ended.contains(t)) =>
        {
            Some(match stop_reason {
                StopReason::EndTurn {} => "end_turn",
                StopReason::RequiresAction { .. } => "requires_action",
                StopReason::RetriesExhausted {} => "retries_exhausted",
                StopReason::BudgetReached {} => "budget_reached",
            })
        }
        _ => None,
    })
}

/// A compaction that ended `outcome` (`compacted`, `no_summary`, `failed`),
/// written by `mode` for `reason` (`estimate`, `context_full`).
pub(crate) fn compaction(outcome: &'static str, mode: &'static str, reason: &'static str) {
    let attributes =
        [KeyValue::new("outcome", outcome), KeyValue::new("mode", mode), KeyValue::new("reason", reason)];
    instruments().compactions.add(1, &attributes);
}

/// An MCP tool call that ended `outcome` (`ok`, `tool_error`, `unreachable`).
pub(crate) fn mcp_call(outcome: &'static str) {
    instruments().mcp_calls.add(1, &[KeyValue::new("outcome", outcome)]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_counted_by_its_own_thread_s_stop_and_not_by_the_session_s() {
        let (failed, parked) = (ThreadId::generate(), ThreadId::generate());
        let idle = |thread: &ThreadId, stop_reason| {
            let agent_name = "a".into();
            let mut e = Event::new(
                SessionEvent::ThreadStatusIdle { agent_name, stop_reason, stop_details: None }.into(),
            );
            e.session_thread_id = Some(thread.clone());
            e
        };
        let events = [
            idle(&failed, StopReason::RetriesExhausted {}),
            idle(&parked, StopReason::EndTurn {}),
            Event::new(SessionEvent::StatusIdle { stop_reason: StopReason::BudgetReached {} }.into()),
        ];
        assert_eq!(stops(&events, std::slice::from_ref(&failed)).collect::<Vec<_>>(), ["retries_exhausted"]);
        assert_eq!(stops(&events, &[]).count(), 0, "an idle that ended no turn");
    }
}
