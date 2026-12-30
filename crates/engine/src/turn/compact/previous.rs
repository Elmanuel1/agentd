//! The model calls just before the next one, which decide where a request to
//! a model with explicit cache points marks its prefix.

use sessions::events::{Event, EventPayload, SpanEvent};

use super::checkpoint::is_compaction;
use crate::model::PreviousCall;
use crate::turn::history::Kept;
use crate::turn::sent::CALLED;

/// The last call of `events` (one thread's, oldest first), when it answered
/// and went to `model`.
pub fn previous_call(events: &[&Event], kept: &Kept, model: &str) -> Option<PreviousCall> {
    let is_start = |e: &&&Event| matches!(e.payload, EventPayload::Span(SpanEvent::ModelRequestStart {}));
    let mut starts = events.iter().rev().filter(is_start);
    let last = starts.next()?;
    let prompt_tokens = prompt_tokens(events, kept, last, model)?;
    let turn = |start: &Event| !is_compaction(start, kept);
    let turns = match turn(last) {
        false => 0,
        true => {
            1 + usize::from(
                starts
                    .next()
                    .is_some_and(|s| turn(s) && self::prompt_tokens(events, kept, s, model).is_some()),
            )
        }
    };
    Some(PreviousCall { prompt_tokens, turns })
}

/// Every input token the call `start` opened reported; `None` when it failed
/// or went to another model.
fn prompt_tokens(events: &[&Event], kept: &Kept, start: &Event, model: &str) -> Option<u64> {
    (kept.get(&start.id)?.get(CALLED)?.as_str()? == model).then_some(())?;
    events.iter().find_map(|e| match &e.payload {
        EventPayload::Span(SpanEvent::ModelRequestEnd {
            model_request_start_id,
            is_error: false,
            model_usage,
        }) if *model_request_start_id == start.id => {
            let t = &model_usage.tokens;
            Some(t.input_tokens + t.cache_read_input_tokens + t.cache_creation_input_tokens)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests;
