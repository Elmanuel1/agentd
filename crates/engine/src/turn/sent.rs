//! A call's inputs where the call read them. A step reads the log, then writes
//! its `span.model_request_start`; an input another writer commits meanwhile,
//! one the log orders before an earlier-read event, or one still queued when
//! the step read it sits before the start, though the call never saw it.
//! Replayed there it would change a message the model already answered, which
//! the Messages API refuses once that answer carries signed thinking. So each
//! call keeps beside its start the inputs it took, and the prompt places any
//! other input of its window just before the next call, where it was first
//! read: the conversation only ever grows at its end.

use serde_json::{Value, json};
use sessions::events::{AgentEvent, Event, EventId, EventPayload, SpanEvent, UserEvent};

use crate::turn::history::Kept;

const TOOK: &str = "took";
/// The model a call went to, kept beside its start.
pub const CALLED: &str = "model";

/// What the loop keeps beside a call's start: the inputs its prompt `took`,
/// and the `model` it goes to.
pub fn beside(took: &[EventId], model: &str) -> Value {
    json!({ TOOK: took, CALLED: model })
}

/// The inputs `prompt` (as [`as_sent`] orders it) holds after its last call:
/// the ones the next call reads first.
pub fn took(prompt: &[&Event]) -> Vec<EventId> {
    let last = prompt.iter().rposition(|e| is_start(e)).map_or(0, |i| i + 1);
    prompt.iter().skip(last).filter(|e| input(e) && read(e)).map(|e| e.id.clone()).collect()
}

/// `events` (one thread's, oldest first) with each input a call did not take
/// moved to just before the next call. A start with nothing kept moves nothing.
pub fn as_sent<'a>(events: &[&'a Event], kept: &Kept) -> Vec<&'a Event> {
    let mut out: Vec<&'a Event> = Vec::with_capacity(events.len());
    let mut window = 0;
    let mut late: Vec<&'a Event> = Vec::new();
    for &ev in events {
        if !is_start(ev) {
            out.push(ev);
            continue;
        }
        let took = taken(kept, &ev.id);
        let mut between = out.split_off(window);
        between.append(&mut late);
        for e in between {
            match &took {
                Some(t) if input(e) && !t.contains(&e.id.as_str()) => late.push(e),
                _ => out.push(e),
            }
        }
        out.push(ev);
        window = out.len();
    }
    out.append(&mut late);
    out
}

fn taken<'k>(kept: &'k Kept, start: &EventId) -> Option<Vec<&'k str>> {
    let ids = kept.get(start)?.get(TOOK)?.as_array()?;
    Some(ids.iter().filter_map(Value::as_str).collect())
}

fn is_start(e: &Event) -> bool {
    matches!(e.payload, EventPayload::Span(SpanEvent::ModelRequestStart {}))
}

/// An event the rebuild turns into user-side input.
fn input(e: &Event) -> bool {
    matches!(
        &e.payload,
        EventPayload::Agent(AgentEvent::ThreadMessageReceived { .. })
            | EventPayload::Span(SpanEvent::OutcomeEvaluationEnd { .. })
            | EventPayload::User(
                UserEvent::Message { .. }
                    | UserEvent::SystemMessage { .. }
                    | UserEvent::DefineOutcome { .. }
                    | UserEvent::Interrupt {}
            )
    )
}

/// Whether the rebuild counts `e` yet: a client event once processed.
fn read(e: &Event) -> bool {
    !matches!(e.payload, EventPayload::User(_)) || e.processed_at.is_some()
}
