//! The end of a turn that has continued its cut-off replies as often as it may.

use serde_json::json;
use sessions::events::{SessionEvent, StopReason};
use sessions::steps::StepEnd;
use sessions::types::Session;

use super::compact::Opened;
use super::reply::Led;
use super::stall::abandoned;
use crate::model::{ModelResponse, StopKind};

/// Stop the turn, as live's turns stop only on `end_turn`,
/// `requires_action`, `budget_reached` or `retries_exhausted`, never as if it
/// had finished.
pub(super) fn stop_cut_off(
    out: &mut Led,
    opened: &Opened<'_>,
    session: &Session,
    reply: &ModelResponse,
    continued: u32,
) {
    let (turn, thread) = (opened.turn, opened.thread);
    let reached = match reply.stop {
        StopKind::ContextFull => "filled the context window".to_owned(),
        _ => format!("reached the maximum output length ({} tokens)", reply.usage.output_tokens),
    };
    let message = format!(
        "The model's response {reached} after {continued} continuations in this turn \
         (AGENTD_MAX_CONTINUATIONS); the turn stopped."
    );
    let error = json!({"type": "model_error", "message": message});
    out.events.push(turn.event(SessionEvent::Error { error }));
    let why = "The grader's responses kept being cut off before it gave a grade.";
    let (stopped, evaluation) = abandoned(turn, session, thread, StopReason::RetriesExhausted {}, why);
    out.events.extend(stopped);
    out.evaluation = evaluation;
    out.end = StepEnd::Done;
}
