//! Where a taken answer belongs, and the results an interrupt posts.

use sessions::events::{Event, EventId, StopReason, UserEvent};
use sessions::types::ThreadId;
use shared::ContentBlock;

use super::super::status::{held, last_interrupt, unfinished};
use super::super::team::Thread;
use super::super::turn::thread_idle;
use super::mcp::refusal;
use super::{INTERRUPTED, Taken};
use crate::turn::history::{History, Unanswered};

/// The thread of the call `answer` answers.
pub(super) fn thread_of(log: &[Event], answer: &Event) -> Option<ThreadId> {
    let (tool_use_id, _) = answer.payload.answered_call()?;
    log.iter().find(|e| e.id == *tool_use_id).and_then(|e| e.session_thread_id.clone())
}

/// What an interrupt posts for `thread`: the error result live gives each call
/// it cut off, whoever was to answer it, then the idle of a delegate that was
/// mid-turn or got one. The session's own idle covers the primary thread.
pub(in crate::worker) fn stop(thread: &Thread, history: &History, read: &[Event]) -> Vec<Event> {
    let closed = close(thread, history.unanswered.iter().chain(&history.lapsed), read);
    let idles = !thread.primary && (unfinished(read, &thread.id) || !closed.is_empty());
    idled(thread, closed, idles)
}

/// The same for the calls an interrupt already taken left without a result:
/// those open when it came, and those of a reply that landed after it. Only
/// the session's step closes calls, so each gets one result.
pub(in crate::worker) fn lapse(thread: &Thread, history: &History, read: &[Event]) -> Vec<Event> {
    let stopped = history.halted || held(read, thread);
    let before = last_interrupt(read).and_then(|i| read.get(..i)).unwrap_or_default();
    let left = history.unanswered.iter().filter(|u| stopped || before.iter().any(|e| e.id.as_str() == u.id));
    let closed = close(thread, history.lapsed.iter().chain(left), read);
    let idles = (!thread.primary || history.halted) && !closed.is_empty();
    idled(thread, closed, idles)
}

fn close<'a>(thread: &Thread, calls: impl Iterator<Item = &'a Unanswered>, read: &[Event]) -> Vec<Event> {
    let turn = thread.turn();
    let result = |call: &Unanswered| {
        let id = EventId::parse(&call.id).ok()?;
        Some(match call.custom {
            true => turn.event(UserEvent::CustomToolResult {
                custom_tool_use_id: id,
                content: vec![ContentBlock::text(INTERRUPTED)],
                is_error: true,
            }),
            false => refusal(read, &turn, &id, INTERRUPTED.to_owned()),
        })
    };
    calls.filter_map(result).collect()
}

/// `closed`, then the thread's idle when it `idles`: a result after a
/// delegate's idle would read as new input for it.
fn idled(thread: &Thread, closed: Vec<Event>, idles: bool) -> Vec<Event> {
    let turn = thread.turn();
    let idle = idles.then(|| turn.lifecycle(thread_idle(&turn, StopReason::EndTurn {})));
    closed.into_iter().chain(idle).collect()
}

impl Taken {
    /// Whether no interrupt stops the step's thread: the client sent more
    /// since, and each call one left open has its result in the log.
    pub(in crate::worker) fn goes_on(&self) -> bool {
        !self.history.halted && self.history.lapsed.is_empty() && !held(&self.read, &self.thread)
    }
}
