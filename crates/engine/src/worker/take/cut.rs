//! Where a taken answer belongs, and the results an interrupt posts.

use sessions::events::{Event, EventId, StopReason, UserEvent};
use sessions::types::ThreadId;
use shared::ContentBlock;

use super::super::status::last_interrupt;
use super::super::team::Thread;
use super::super::turn::{Turn, thread_idle};
use super::INTERRUPTED;
use super::mcp::refusal;
use crate::turn::history::{History, Unanswered};

/// The thread of the call `answer` answers.
pub(super) fn thread_of(log: &[Event], answer: &Event) -> Option<ThreadId> {
    let (tool_use_id, _) = answer.payload.answered_call()?;
    log.iter().find(|e| e.id == *tool_use_id).and_then(|e| e.session_thread_id.clone())
}

/// The error results live posts for the calls an interrupt cut off, whoever
/// was to answer them: each as its kind of call records one.
pub(in crate::worker) fn cut_off(turn: &Turn, history: &History, log: &[Event]) -> Vec<Event> {
    history.unanswered.iter().chain(&history.lapsed).filter_map(|u| closing(turn, u, log)).collect()
}

/// The same results for the calls an interrupt already taken left without one.
pub(in crate::worker) fn lapsed(turn: &Turn, history: &History, log: &[Event]) -> Vec<Event> {
    let before = last_interrupt(log).and_then(|i| log.get(..i)).unwrap_or_default();
    let left = history.unanswered.iter().filter(|u| before.iter().any(|e| e.id.as_str() == u.id));
    history.lapsed.iter().chain(left).filter_map(|u| closing(turn, u, log)).collect()
}

fn closing(turn: &Turn, call: &Unanswered, log: &[Event]) -> Option<Event> {
    let id = EventId::parse(&call.id).ok()?;
    Some(match call.custom {
        true => turn.event(UserEvent::CustomToolResult {
            custom_tool_use_id: id,
            content: vec![ContentBlock::text(INTERRUPTED)],
            is_error: true,
        }),
        false => refusal(log, turn, &id, INTERRUPTED.to_owned()),
    })
}

/// The results in `closed`, then the idle of a delegate that was `working` or
/// got one: a result after its idle would read as new input for it.
pub(in crate::worker) fn stop(thread: &Thread, closed: Vec<Event>, working: bool) -> Vec<Event> {
    let turn = thread.turn();
    let idles = !thread.primary && (working || !closed.is_empty());
    let idle = idles.then(|| turn.lifecycle(thread_idle(&turn, StopReason::EndTurn {})));
    closed.into_iter().chain(idle).collect()
}
