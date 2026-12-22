//! A thread's latest checkpoint and the events its prompt reads after it.
//! The checkpoint is an `agent.thread_context_compacted` event; what it
//! holds (the summary, the last event it covers, the model that wrote it)
//! is kept beside the event, which the API serves with live's fields only.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sessions::events::{AgentEvent, Event, EventId, EventPayload, SpanEvent};

use crate::model::{Block, Message, Role};
use crate::turn::history::{Kept, filled_context};
use crate::turn::sent::{CALLED, as_sent};

/// A compaction's result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Checkpoint {
    /// The last event the summary covers.
    pub through: EventId,
    /// That event's `seq`: one checkpoint per thread and covered event (V11).
    pub through_seq: i64,
    /// Where the next step's read starts: the lowest `seq` the prompt sends
    /// from the covered event on, an input moved past the cut included.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_seq: Option<i64>,
    /// The model that wrote it.
    pub model: String,
    /// The Messages API's signed block, for an Anthropic model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<Block>,
    /// The summary text, for any other model.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl Checkpoint {
    /// What the loop keeps beside the checkpoint event.
    pub fn kept(&self) -> Value {
        serde_json::json!({ "checkpoint": self })
    }

    /// The message a later prompt starts with: the signed block as it came,
    /// or the summary as the user's text.
    pub fn message(&self) -> Message {
        match (&self.block, &self.summary) {
            (Some(block), _) => Message { role: Role::Assistant, content: vec![block.clone()] },
            (None, summary) => Message {
                role: Role::User,
                content: vec![Block::text(format!(
                    "A summary of the conversation so far:\n\n{}",
                    summary.as_deref().unwrap_or_default()
                ))],
            },
        }
    }

    /// Its size, in the estimate's tokens.
    pub fn bytes(&self) -> u64 {
        let text = match (&self.block, &self.summary) {
            (Some(Block::Compaction { content, .. }), _) => content.len(),
            (_, Some(s)) => s.len(),
            _ => 0,
        };
        u64::try_from(text).unwrap_or(u64::MAX)
    }
}

/// The marker kept beside a compaction call's `span.model_request_start`,
/// with the `model` it goes to.
pub fn attempt(model: &str) -> Value {
    serde_json::json!({ "compaction": true, CALLED: model })
}

/// A thread's events as its prompt reads them.
#[derive(Debug, Default)]
pub struct View<'a> {
    /// The latest checkpoint.
    pub checkpoint: Option<Checkpoint>,
    /// The events after the last one it covers, compaction calls left out,
    /// each input where its call read it.
    pub prompt: Vec<&'a Event>,
    /// The events written after the checkpoint itself, whose calls' usage
    /// counts only the prompt since it.
    pub since: Vec<&'a Event>,
    /// The thread's latest model call was a compaction that left no
    /// checkpoint: the next call is the turn's (CP-10).
    pub attempted: bool,
    /// The thread's latest model call was a compaction, whatever it left.
    pub compacted: bool,
    /// The latest reply stopped on a full context window: the thread compacts
    /// before its next call.
    pub context_full: bool,
    /// That reply's call came right after a compaction.
    pub refilled: bool,
}

fn marked(kept: &Kept, id: &EventId) -> bool {
    kept.get(id).is_some_and(|k| k.get("compaction") == Some(&Value::Bool(true)))
}

/// Whether `e` belongs to a compaction call: its start, its end or its checkpoint.
pub fn is_compaction(e: &Event, kept: &Kept) -> bool {
    match &e.payload {
        EventPayload::Span(SpanEvent::ModelRequestStart {}) => marked(kept, &e.id),
        EventPayload::Span(SpanEvent::ModelRequestEnd { model_request_start_id, .. }) => {
            marked(kept, model_request_start_id)
        }
        EventPayload::Agent(AgentEvent::ThreadContextCompacted {}) => true,
        _ => false,
    }
}

/// The latest checkpoint in `events`, and where it is.
fn latest(events: &[&Event], kept: &Kept) -> Option<(usize, Checkpoint)> {
    events.iter().enumerate().rev().find_map(|(i, e)| {
        let is = matches!(e.payload, EventPayload::Agent(AgentEvent::ThreadContextCompacted {}));
        let cp: Checkpoint = serde_json::from_value(kept.get(&e.id)?.get("checkpoint")?.clone()).ok()?;
        is.then_some((i, cp))
    })
}

/// `events` (one thread's, oldest first) without the inputs its latest
/// checkpoint covers whose calls were not read. A read from a checkpoint
/// still brings every client message, and with no call to have taken it a
/// covered one would pass for new. A thread read whole keeps every event.
pub fn uncovered<'a>(events: &[&'a Event], kept: &Kept) -> Vec<&'a Event> {
    let from = latest(events, kept).map_or(i64::MIN, |(_, cp)| cp.from_seq.unwrap_or(cp.through_seq));
    let seq = |e: &Event| kept.get(&e.id).and_then(|k| k.get("seq")).and_then(Value::as_i64);
    let covered = |e: &Event| seq(e).is_some_and(|seq| seq < from);
    let call = |e: &Event| matches!(e.payload, EventPayload::Span(SpanEvent::ModelRequestStart {}));
    let whole = events.iter().any(|e| call(e) && covered(e));
    events.iter().copied().filter(|e| whole || !covered(e)).collect()
}

/// `events` (one thread's, oldest first) read from its latest checkpoint.
pub fn view<'a>(events: &[&'a Event], kept: &Kept) -> View<'a> {
    let flagged = |id: &EventId| marked(kept, id);
    let compaction = |e: &Event| is_compaction(e, kept);
    let latest = latest(events, kept);
    let mut starts = events
        .iter()
        .rev()
        .filter(|e| matches!(e.payload, EventPayload::Span(SpanEvent::ModelRequestStart {})));
    let last_start = starts.next();
    let compacted = last_start.is_some_and(|s| flagged(&s.id));
    let context_full = last_start.is_some_and(|s| {
        events.iter().any(|e| match &e.payload {
            EventPayload::Span(SpanEvent::ModelRequestEnd { model_request_start_id, .. }) => {
                *model_request_start_id == s.id && filled_context(kept, &e.id)
            }
            _ => false,
        })
    });
    let refilled = context_full && starts.next().is_some_and(|s| flagged(&s.id));
    let attempted = last_start.is_some_and(|s| {
        let at = events.iter().position(|e| e.id == s.id).unwrap_or_default();
        flagged(&s.id) && latest.as_ref().is_none_or(|(i, _)| *i < at)
    });
    let after =
        |from: usize| events.iter().skip(from + 1).copied().filter(|e| !compaction(e)).collect::<Vec<_>>();
    // A checkpoint covers a prefix of the prompt as sent, so its cut is found
    // there: an input moved past it was not summarised.
    let all: Vec<&Event> = uncovered(events, kept).into_iter().filter(|e| !compaction(e)).collect();
    let mut sent = as_sent(&all, kept);
    let Some((at, cp)) = latest else {
        return View {
            checkpoint: None,
            prompt: sent,
            since: all,
            attempted,
            compacted,
            context_full,
            refilled,
        };
    };
    let prompt = match sent.iter().position(|e| e.id == cp.through) {
        Some(i) => sent.split_off(i + 1),
        None => as_sent(&after(at), kept),
    };
    let since = after(at);
    View { prompt, since, checkpoint: Some(cp), attempted, compacted, context_full, refilled }
}
