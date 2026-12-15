//! The conversation a thread's model sees, rebuilt from the event log. The
//! log is the only state a turn needs, so any replica can pick a session up.
//!
//! Each `span.model_request_start` opens a step: what the agent emitted goes
//! to its assistant message, and every user-side input up to the next step
//! (tool results first, then text) to the user message after it.

use std::collections::{HashMap, HashSet};

use sessions::events::{AgentEvent, Event, EventId, EventPayload, Rubric, SpanEvent, UserEvent};
use sessions::types::ThreadId;
use shared::ContentBlock;

pub use super::prompt::{feedback_prompt, outcome_prompt};
use crate::model::{Block, Message, Role};
use builder::Builder;
pub use sent::READ_THROUGH;
pub use unanswered::Unanswered;

use super::delegation;
pub use super::delegation::SEND_TO_AGENT;

/// What the loop keeps beside a call's `span.model_request_end` when the
/// call stopped at the output cap and the next call continues it.
pub const CONTINUED: &str = "continued";

/// What the model reads after a reply the output cap cut off, as the Messages
/// API's guide continues one: the reply as it stands, then a user turn
/// asking for the rest (a trailing assistant turn, a prefill, is refused by
/// current models).
pub const CONTINUE: &str = "Your response was cut off because it reached the maximum output length. \
Continue from where you left off. A tool call that was cut off did not run: make it again.";

/// Whether the loop marked `id`, a `span.model_request_end`, as continued.
pub fn continued(kept: &Kept, id: &EventId) -> bool {
    kept.get(id).is_some_and(|k| k[CONTINUED].as_bool() == Some(true))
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
/// since the input that opened the turn.
pub fn continuations(events: &[&Event], kept: &Kept) -> u32 {
    let turn = events.iter().rev().take_while(|ev| !opens_turn(ev));
    let marked = turn.filter(|ev| {
        matches!(ev.payload, EventPayload::Span(SpanEvent::ModelRequestEnd { .. })) && continued(kept, &ev.id)
    });
    u32::try_from(marked.count()).unwrap_or(u32::MAX)
}

/// The text so far of the reply the next call continues: the text of the
/// continued calls `events` (one thread's, oldest first) ends with, in order
/// and joined as written, since each goes on where the last stopped. Empty
/// when the last call was not continued.
pub fn continued_text(events: &[&Event], kept: &Kept) -> String {
    let mut chunks = Vec::new();
    for ev in events.iter().rev() {
        match &ev.payload {
            EventPayload::Span(SpanEvent::ModelRequestEnd { .. }) if continued(kept, &ev.id) => {}
            EventPayload::Agent(AgentEvent::Message { content }) => chunks.push(texts(content)),
            EventPayload::Span(SpanEvent::ModelRequestStart {})
            | EventPayload::Agent(AgentEvent::Thinking { .. }) => {}
            // Queued behind the turn, not yet taken.
            EventPayload::User(_) if ev.processed_at.is_none() => {}
            _ => break,
        }
    }
    chunks.reverse();
    chunks.concat()
}

/// What a thread's log says.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct History {
    /// The conversation.
    pub messages: Vec<Message>,
    /// Tool calls awaiting the client, oldest first.
    pub unanswered: Vec<Unanswered>,
    /// The client interrupted the turn and has sent nothing since.
    pub halted: bool,
}

impl History {
    /// Whether the conversation ends on input the model has not answered.
    pub fn awaits_model(&self) -> bool {
        !self.halted
            && self.unanswered.is_empty()
            && self.messages.last().is_some_and(|m| m.role == Role::User)
    }
}

/// The events of one thread: `None` is the primary thread, which owns the
/// client events but for answers to another thread's calls; a secondary
/// thread gets the client answers to its own tool calls.
pub fn thread_events<'a>(all: &'a [Event], scope: Option<&ThreadId>) -> Vec<&'a Event> {
    let own = |e: &Event| e.session_thread_id.as_ref() == scope;
    let calls: HashSet<&str> = all.iter().filter(|e| own(e)).map(|e| e.id.as_str()).collect();
    all.iter()
        .filter(|e| match (&e.payload, scope) {
            (EventPayload::User(u), Some(_)) => answer_to(u).is_some_and(|id| calls.contains(id)),
            (EventPayload::User(u), None) => answer_to(u).is_none_or(|id| calls.contains(id)),
            (EventPayload::Session(_), _) => false,
            _ => own(e),
        })
        .collect()
}

fn answer_to(u: &UserEvent) -> Option<&str> {
    match u {
        UserEvent::CustomToolResult { custom_tool_use_id, .. } => Some(custom_tool_use_id.as_str()),
        UserEvent::ToolResult { tool_use_id, .. } => Some(tool_use_id.as_str()),
        _ => None,
    }
}

fn texts(content: &[ContentBlock]) -> String {
    content.iter().filter_map(ContentBlock::as_text).collect::<Vec<_>>().join("\n")
}

/// What the loop kept beside events (their `engine` object), by event id.
pub type Kept = HashMap<EventId, serde_json::Value>;

/// Rebuild `events` (one thread's, oldest first) into its conversation.
/// `rubrics` holds the text of rubric files by file id. A tool call with no
/// result that the client does not owe gets an error result, so the
/// conversation stays valid after an interrupted step.
pub fn rebuild(events: &[&Event], rubrics: &HashMap<String, String>, kept: &Kept) -> History {
    let mut b = Builder::default();
    for ev in sent::as_sent(events, kept) {
        let id = ev.id.as_str().to_owned();
        match &ev.payload {
            EventPayload::Span(SpanEvent::ModelRequestStart {}) => b.step(),
            EventPayload::Span(SpanEvent::ModelRequestEnd { .. }) if continued(kept, &ev.id) => {
                b.text(CONTINUE.to_owned())
            }
            // Its signed blocks go back unmodified, first in its call's message.
            EventPayload::Agent(AgentEvent::Thinking { .. }) => b.assistant.extend(
                kept.get(&ev.id)
                    .and_then(|k| serde_json::from_value::<Vec<Block>>(k["thinking"].clone()).ok())
                    .unwrap_or_default(),
            ),
            EventPayload::Span(SpanEvent::OutcomeEvaluationEnd { result, explanation, .. }) => {
                b.text(feedback_prompt(*result, explanation.as_deref().unwrap_or_default()));
            }
            EventPayload::Agent(AgentEvent::Message { content }) => {
                b.assistant.push(Block::text(texts(content)))
            }
            EventPayload::Agent(AgentEvent::ToolUse { name, input, evaluated_permission, .. }) => {
                b.call(id.clone(), name, input);
                if evaluated_permission.as_deref() == Some("ask") {
                    b.owed.insert(id);
                }
            }
            EventPayload::Agent(AgentEvent::CustomToolUse { name, input }) => {
                b.call(id.clone(), name, input);
                b.custom.insert(id);
            }
            EventPayload::Agent(AgentEvent::McpToolUse {
                mcp_server_name,
                name,
                input,
                evaluated_permission,
                ..
            }) => {
                b.call(id.clone(), &super::policy::model_name(mcp_server_name, name), input);
                if evaluated_permission.as_deref() == Some("ask") {
                    b.owed.insert(id.clone());
                }
                b.mcp.insert(id, mcp_server_name.clone());
            }
            EventPayload::Agent(AgentEvent::ThreadMessageSent {
                content,
                to_agent_name,
                to_session_thread_id,
            }) => {
                // Replayed as the coordinator called it: the send the loop kept
                // as opening its thread is the `create_agent` that opened it,
                // a later one a `send_to_agent` to it, each with live's result.
                if ev.session_thread_id.is_none() {
                    let (thread, message) = (to_session_thread_id, texts(content));
                    let opened = kept.get(&ev.id).and_then(|k| k["opened"].as_bool()).unwrap_or_default();
                    let (name, input, result) = match opened {
                        true => {
                            let agent = to_agent_name.as_deref().unwrap_or_default();
                            let input = serde_json::json!({"agent_name": agent, "task": message});
                            (delegation::CREATE_AGENT, input, delegation::created(thread, agent))
                        }
                        false => {
                            let input = serde_json::json!({"thread_id": thread, "message": message});
                            (SEND_TO_AGENT, input, delegation::sent(thread))
                        }
                    };
                    b.call(id.clone(), name, &input);
                    b.result(id, result, false);
                }
            }
            EventPayload::Agent(AgentEvent::ToolResult { tool_use_id, content, is_error })
            | EventPayload::Agent(AgentEvent::McpToolResult {
                mcp_tool_use_id: tool_use_id,
                content,
                is_error,
            }) => {
                b.result(tool_use_id.as_str().to_owned(), texts(content), *is_error);
            }
            EventPayload::Agent(AgentEvent::ThreadMessageReceived {
                content,
                from_agent_name,
                from_session_thread_id,
            }) => match ev.session_thread_id {
                None => {
                    b.text(delegation::notification(from_agent_name, from_session_thread_id, &texts(content)))
                }
                Some(_) => b.text(texts(content)),
            },
            EventPayload::User(UserEvent::Interrupt {}) if ev.processed_at.is_some() => b.halted = true,
            EventPayload::User(u) if ev.processed_at.is_some() => match u {
                UserEvent::Message { content } => {
                    b.halted = false;
                    b.text(texts(content));
                }
                UserEvent::SystemMessage { content } => {
                    b.halted = false;
                    b.text(format!("<system>{}</system>", texts(content)))
                }
                UserEvent::DefineOutcome { description, rubric, .. } => {
                    b.halted = false;
                    let rubric = match rubric {
                        Rubric::Text { content } => content.clone(),
                        Rubric::File { file_id } => rubrics.get(file_id).cloned().unwrap_or_default(),
                    };
                    b.text(outcome_prompt(description, &rubric));
                }
                UserEvent::CustomToolResult { custom_tool_use_id: tid, content, is_error }
                | UserEvent::ToolResult { tool_use_id: tid, content, is_error } => {
                    b.result(tid.as_str().to_owned(), texts(content), *is_error);
                }
                UserEvent::ToolConfirmation { .. } | UserEvent::Interrupt {} => {}
            },
            _ => {}
        }
    }
    b.finish()
}

mod builder;
mod sent;
mod unanswered;

#[cfg(test)]
mod tests;
