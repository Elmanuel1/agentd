//! A reply the output cap or a full context window cut off, and the calls
//! that continue it.

use serde_json::{Value, json};
use sessions::events::{AgentEvent, Event, EventId, EventPayload, SpanEvent, UserEvent};

use super::{CONTINUED, Kept, continued, texts};
use crate::model::ModelResponse;
use crate::turn::compact::checkpoint::{is_compaction, left_out, seq_of};

/// Kept beside the end of a call whose reply filled the context window.
const CONTEXT_FULL: &str = "context_full";

/// `kept` with what the next step needs of a reply that was cut off: whether
/// the next call `continues` it, and whether the thread must compact first.
pub fn cut_marker(kept: Option<Value>, reply: &ModelResponse, continues: bool) -> Option<Value> {
    let full = reply.stop == crate::model::StopKind::ContextFull;
    let marks = [(CONTINUED, reply.cut_off() && continues), (CONTEXT_FULL, full)];
    marks.into_iter().filter(|(_, set)| *set).fold(kept, |kept, (mark, _)| {
        let mut kept = kept.unwrap_or_else(|| json!({}));
        crate::json::set(&mut kept, mark, Value::Bool(true));
        Some(kept)
    })
}

/// Whether the reply of the call that `end` ended filled the context window.
pub fn filled_context(kept: &Kept, end: &EventId) -> bool {
    kept.get(end).is_some_and(|k| k.get(CONTEXT_FULL) == Some(&Value::Bool(true)))
}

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
/// since the input that opened the turn, those a checkpoint covers included.
pub fn continuations(events: &[&Event], kept: &Kept) -> u32 {
    continuations_below(events, kept, i64::MAX)
}

/// The [`continuations`] whose end is numbered below `seq`.
pub fn continuations_below(events: &[&Event], kept: &Kept, seq: i64) -> u32 {
    let opened = events.iter().rposition(|ev| opens_turn(ev));
    let turn = events.iter().skip(opened.map_or(0, |i| i + 1));
    let marked = turn.filter(|ev| {
        matches!(ev.payload, EventPayload::Span(SpanEvent::ModelRequestEnd { .. }))
            && continued(kept, &ev.id)
            && seq_of(ev, kept).is_none_or(|at| at < seq)
    });
    let earlier = opened.map_or_else(|| left_out(events, kept), |_| 0);
    earlier.saturating_add(u32::try_from(marked.count()).unwrap_or(u32::MAX))
}

/// The events of the reply the next call continues, newest first: the
/// continued calls `events` (one thread's, oldest first) ends with, and any
/// compaction between them.
fn reply<'a, 'b>(events: &'b [&'a Event], kept: &'b Kept) -> impl Iterator<Item = &'a Event> + 'b {
    events.iter().rev().copied().take_while(move |ev| match &ev.payload {
        _ if is_compaction(ev, kept) => true,
        EventPayload::Span(SpanEvent::ModelRequestEnd { .. }) => continued(kept, &ev.id),
        EventPayload::Span(SpanEvent::ModelRequestStart {})
        | EventPayload::Agent(AgentEvent::Message { .. } | AgentEvent::Thinking { .. }) => true,
        // Queued behind the turn, not yet taken.
        EventPayload::User(_) => ev.processed_at.is_none(),
        _ => false,
    })
}

/// The text so far of the reply the next call continues, joined as written,
/// since each call goes on where the last stopped. Empty when the last call
/// was not continued.
pub fn continued_text(events: &[&Event], kept: &Kept) -> String {
    let mut chunks: Vec<String> = reply(events, kept)
        .filter_map(|ev| match &ev.payload {
            EventPayload::Agent(AgentEvent::Message { content }) => Some(texts(content)),
            _ => None,
        })
        .collect();
    chunks.reverse();
    chunks.concat()
}

/// Whether the reply the next call continues has a compaction inside it, so
/// part of its text can lie before the thread's checkpoint.
pub fn continues_across_compaction(events: &[&Event], kept: &Kept) -> bool {
    let (mut cut, mut compacted) = (false, false);
    for ev in reply(events, kept) {
        if is_compaction(ev, kept) {
            compacted = true;
        } else if matches!(ev.payload, EventPayload::Span(SpanEvent::ModelRequestEnd { .. })) {
            cut = true;
        }
    }
    cut && compacted
}
