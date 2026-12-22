//! Whether a thread's prompt fits its model's window before a call: capped,
//! or compacted first once it passes 80% of the window (CP-4) or a reply
//! stopped because the window was full.

use std::collections::HashMap;

use sessions::events::{Event, SpanEvent};
use sessions::types::SessionId;
use shared::prices::lists;
use shared::route::route;

use super::Loop;
use super::grade::conversation;
use super::team::Thread;
use crate::model::{Compact, CompactionMode, Message, ModelError};
use crate::turn::compact::checkpoint;
use crate::turn::compact::estimate::estimate;
use crate::turn::compact::next::{Next, next};
use crate::turn::compact::prompt::cap;
use crate::turn::compact::{BYTES_PER_TOKEN, summary};
use crate::turn::history::cutoff::continuations_below;
use crate::turn::history::{History, Kept, rebuild, thread_events};
use crate::turn::sent::as_sent;

/// A compaction the step runs instead of its turn.
pub(super) struct Compacting {
    pub(super) messages: Vec<Message>,
    pub(super) through: summary::Through,
    /// What the model is asked for.
    pub(super) ask: Compact,
    /// The handoff that replaces it when the provider refuses its own compaction.
    pub(super) handoff: Compact,
    /// Why the thread compacts (`estimate`, `context_full`).
    pub(super) reason: &'static str,
}

/// What the step's call needs from the thread's log.
pub(super) struct Log<'a> {
    pub(super) session: &'a SessionId,
    pub(super) read: &'a [Event],
    pub(super) kept: &'a Kept,
    pub(super) rubrics: &'a HashMap<String, String>,
}

impl Loop {
    /// Cap `history`'s tool results; the compaction to run first when the prompt needs one (CP-4, CP-12) and
    /// the last call was not a compaction (CP-10), or when the last reply filled the window.
    pub(super) async fn fit(
        &self,
        thread: &Thread,
        log: &Log<'_>,
        history: &mut History,
    ) -> Result<Option<Compacting>, ModelError> {
        let model = &thread.agent.config.model.id;
        let window = self.models.retry.limits(self.models.client.as_ref(), model).await?.window;
        let scope = (!thread.primary).then(|| thread.id.clone());
        let events = thread_events(log.read, scope.as_ref());
        let view = checkpoint::view(&events, log.kept);
        let c = self.models.compaction;
        let tier = c.tier(estimate(&view), window);
        cap(&mut history.messages, c.tool_output_limit);
        let (cut, reason) = match next(&view, tier, model) {
            Next::Turn => return Ok(None),
            Next::Compact { cut, reason } => (cut, reason),
            Next::Overflowed(why) => {
                tracing::warn!(session = %log.session, thread = %thread.id, model = %model, "loop: {why}");
                return Err(ModelError::fatal("context_full", format!("{why} (model `{model}`)")));
            }
        };
        // The oldest model calls go until the request fits the window (CP-11).
        let from = {
            let size = |from: usize| {
                let part = view.prompt.get(from..cut).unwrap_or_default();
                let n: usize = part.iter().map(|e| serde_json::to_string(e).map_or(0, |s| s.len())).sum();
                u64::try_from(n).unwrap_or(u64::MAX) / BYTES_PER_TOKEN
                    + view.checkpoint.as_ref().map_or(0, |c| c.bytes() / BYTES_PER_TOKEN)
            };
            let starts = view.prompt.iter().enumerate().filter(|(i, e)| {
                *i < cut
                    && matches!(
                        e.payload,
                        sessions::events::EventPayload::Span(SpanEvent::ModelRequestStart {})
                    )
            });
            let mut from = 0;
            for (i, _) in starts {
                if size(from) * 10 <= window * 9 {
                    break;
                }
                from = i;
            }
            from
        };
        let part: Vec<&Event> = view.prompt.get(from..cut).unwrap_or_default().to_vec();
        let mut summarised = rebuild(&part, log.rubrics, log.kept);
        if let Some(outcome) = &thread.grading {
            summarised = conversation(outcome, log.rubrics, summarised);
        }
        let mut messages = summarised.messages;
        if let Some(cp) = &view.checkpoint {
            messages.insert(0, cp.message());
        }
        cap(&mut messages, c.tool_output_limit);
        let Some(at) = cut.checked_sub(1) else { return Ok(None) };
        let Some(last) = view.prompt.get(at) else { return Ok(None) };
        let seq_of = |e: &&Event| checkpoint::seq_of(e, log.kept);
        let seq = seq_of(last).unwrap_or_default();
        // An input the prompt moved past the cut can be numbered below `last`.
        let from_seq = view.prompt.iter().skip(at).filter_map(seq_of).min().unwrap_or(seq);
        let own = as_sent(&checkpoint::uncovered(&events, log.kept), log.kept);
        let continued = continuations_below(&own, log.kept, from_seq);
        let through = summary::Through { id: last.id.clone(), seq, from_seq, continued };
        let mode = route(model).map_or(CompactionMode::Handoff, |r| r.compaction(model, &lists()));
        let ask = |mode| Compact { mode, instructions: summary::instructions(&view.prompt, mode) };
        let handoff = ask(CompactionMode::Handoff);
        Ok(Some(Compacting { messages, through, ask: ask(mode), handoff, reason }))
    }
}
