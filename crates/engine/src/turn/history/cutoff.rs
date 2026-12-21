//! A reply the output cap cut off, and the calls that continue it.

use sessions::events::{AgentEvent, Event, EventPayload, SpanEvent, UserEvent};

use super::{Kept, continued, texts};

/// Whether `ev` starts a turn of its thread: an input from the client, a
/// message from another thread, or a grader's feedback. Tool calls, their
/// results and compactions happen within a turn.
fn opens_turn(ev: &Event) -> bool {
    match &ev.payload {
        EventPayload::User(u) => {
            ev.processed_at.is_some()
                && matches!(
                    u,
                    UserEvent::Message { .. }
                        | UserEvent::SystemMessage { .. }
                        | UserEvent::DefineOutcome { .. }
                        | UserEvent::Interrupt {}
                )
        }
        EventPayload::Agent(AgentEvent::ThreadMessageReceived { .. })
        | EventPayload::Span(SpanEvent::OutcomeEvaluationEnd { .. }) => true,
        _ => false,
    }
}

/// The calls of the thread's current turn that continued a reply the output
/// cap cut off, in `events` (one thread's, oldest first): every such call
/// since the input that opened the turn.
pub fn continuations(events: &[&Event], kept: &Kept) -> u32 {
    let turn = events.iter().rev().take_while(|ev| !opens_turn(ev));
    let marked = turn.filter(|ev| {
        matches!(ev.payload, EventPayload::Span(SpanEvent::ModelRequestEnd { .. })) && continued(kept, &ev.id)
    });
    u32::try_from(marked.count()).unwrap_or(u32::MAX)
}

/// The text so far of the reply the next call continues: the text of the
/// continued calls `events` (one thread's, oldest first) ends with, in order
/// and joined as written, since each goes on where the last stopped. Empty
/// when the last call was not continued. A call between them that wrote
/// nothing, such as a compaction, is passed over.
pub fn continued_text(events: &[&Event], kept: &Kept) -> String {
    let mut chunks = Vec::new();
    let mut back = events.iter().rev().peekable();
    while let Some(ev) = back.next() {
        match &ev.payload {
            EventPayload::Span(SpanEvent::ModelRequestEnd { .. }) if continued(kept, &ev.id) => {}
            EventPayload::Span(SpanEvent::ModelRequestEnd { model_request_start_id, .. })
                if back.peek().is_some_and(|s| s.id == *model_request_start_id) =>
            {
                back.next();
            }
            EventPayload::Agent(AgentEvent::ThreadContextCompacted {}) => {}
            EventPayload::Agent(AgentEvent::Message { content }) => chunks.push(texts(content)),
            EventPayload::Span(SpanEvent::ModelRequestStart {})
            | EventPayload::Agent(AgentEvent::Thinking { .. }) => {}
            // Queued behind the turn, not yet taken.
            EventPayload::User(_) if ev.processed_at.is_none() => {}
            _ => break,
        }
    }
    chunks.reverse();
    chunks.concat()
}
