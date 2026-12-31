//! Answers that come too late: their call already has its result.

use sessions::events::{ConfirmationResult, Event, EventId, EventPayload, UserEvent};

/// The call `e` decides on, by a result or a confirmation.
fn call_of(e: &Event) -> Option<&EventId> {
    match &e.payload {
        EventPayload::User(UserEvent::ToolConfirmation { tool_use_id, .. }) => Some(tool_use_id),
        payload => payload.answered_call().map(|(call, _)| call),
    }
}

fn allows(e: &Event) -> bool {
    let allow = ConfirmationResult::Allow;
    matches!(&e.payload, EventPayload::User(UserEvent::ToolConfirmation { result, .. }) if *result == allow)
}

/// Whether `e` answers a call that a result or a denial in `log` closed
/// before the agent read `e`: it has no effect, as on live.
pub(super) fn late(log: &[Event], e: &Event) -> bool {
    let Some(call) = call_of(e) else { return false };
    let at = log.iter().position(|r| r.id == e.id).unwrap_or(log.len());
    let first = |i: usize, r: &Event| i < at || (e.processed_at.is_none() && r.processed_at.is_some());
    log.iter().enumerate().any(|(i, r)| r.id != e.id && first(i, r) && !allows(r) && call_of(r) == Some(call))
}
