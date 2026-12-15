//! A call's inputs where the call read them. A step reads the log, then writes
//! its `span.model_request_start`; an input another writer committed between
//! the two (a sub-agent's report, say) sits before the start in the log, but
//! the call never saw it. Replayed there, it would change a message the model
//! already answered, which the Messages API refuses once that answer carries
//! signed thinking. Such an input moves to just after the start, where the
//! next call first read it, so the conversation only ever grows at its end.

use sessions::events::{AgentEvent, Event, EventPayload, SpanEvent, UserEvent};

use super::Kept;

/// What the loop keeps beside a call's `span.model_request_start`: the id of
/// the last event of the thread the call read.
pub const READ_THROUGH: &str = "read_through";

/// `events` (one thread's, oldest first) with each call's late inputs after it.
pub(super) fn as_sent<'a>(events: &[&'a Event], kept: &Kept) -> Vec<&'a Event> {
    let mut out: Vec<&'a Event> = Vec::with_capacity(events.len());
    for &ev in events {
        let read = match ev.payload {
            EventPayload::Span(SpanEvent::ModelRequestStart {}) => read_through(ev, kept, &out),
            _ => None,
        };
        let Some(read) = read else {
            out.push(ev);
            continue;
        };
        let between = out.split_off(read + 1);
        let (late, seen): (Vec<&Event>, Vec<&Event>) = between.into_iter().partition(|e| input(e));
        out.extend(seen);
        out.push(ev);
        out.extend(late);
    }
    out
}

/// Where in `out` the call `start` read through, when the loop kept it.
fn read_through(start: &Event, kept: &Kept, out: &[&Event]) -> Option<usize> {
    let id = kept.get(&start.id)?.get(READ_THROUGH)?.as_str()?;
    out.iter().rposition(|e| e.id.as_str() == id)
}

/// An event the rebuild turns into user-side text: one a call can miss.
fn input(e: &Event) -> bool {
    match &e.payload {
        EventPayload::Agent(AgentEvent::ThreadMessageReceived { .. }) => true,
        EventPayload::Span(SpanEvent::OutcomeEvaluationEnd { .. }) => true,
        EventPayload::User(
            UserEvent::Message { .. } | UserEvent::SystemMessage { .. } | UserEvent::DefineOutcome { .. },
        ) => true,
        _ => false,
    }
}
