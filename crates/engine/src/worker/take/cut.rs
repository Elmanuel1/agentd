//! Where a taken answer belongs, and the results an interrupt posts.

use sessions::events::{Event, EventId, UserEvent};
use sessions::types::ThreadId;
use shared::ContentBlock;

use super::super::turn::Turn;
use super::INTERRUPTED;
use super::mcp::{answered, refusal};
use crate::turn::history::History;

/// The thread of the call `answer` answers.
pub(super) fn thread_of(log: &[Event], answer: &Event) -> Option<ThreadId> {
    let tool_use_id = answered(answer)?;
    log.iter().find(|e| e.id == *tool_use_id).and_then(|e| e.session_thread_id.clone())
}

/// The error results live posts for the calls an interrupt cut off, whoever
/// was to answer them: each as its kind of call records one.
pub(in crate::worker) fn cut_off(turn: &Turn, history: &History, log: &[Event]) -> Vec<Event> {
    history
        .unanswered
        .iter()
        .filter_map(|u| Some((u.custom, EventId::parse(&u.id).ok()?)))
        .map(|(custom, id)| match custom {
            true => turn.event(UserEvent::CustomToolResult {
                custom_tool_use_id: id,
                content: vec![ContentBlock::text(INTERRUPTED)],
                is_error: true,
            }),
            false => refusal(log, turn, &id, INTERRUPTED.to_owned()),
        })
        .collect()
}
