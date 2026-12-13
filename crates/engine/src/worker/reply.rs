//! What a model call's reply leads to: its events, in live's order, and how
//! the step ends. Built-in calls are parked for the session's worker; the
//! client answers confirmations and custom tools.

use agents::types::ModelSpeed;
use sessions::events::{AgentEvent, Event, EventId, EventPayload, SpanEvent, SpanModelUsage, StopReason};
use sessions::steps::StepEnd;
use sessions::types::{OutcomeEvaluation, Session};

use super::grade::{self, Outcome};
use super::team::Thread;
use super::turn::Turn;
use super::usage;
use serde_json::{Value, json};
use shared::ContentBlock;

use crate::model::{Block, ModelResponse, StopKind};
use crate::turn::history::{CONTINUED, Kept};
use crate::turn::policy::{Disposition, Toolbox};

/// What the reply leads to.
pub(super) struct Led {
    pub(super) events: Vec<Event>,
    pub(super) end: StepEnd,
    /// The stop reason when the turn idles.
    pub(super) idle: Option<StopReason>,
    /// The grader's verdict, for the session to record.
    pub(super) evaluation: Option<OutcomeEvaluation>,
    /// Kept beside events: the signed thinking blocks beside `agent.thinking`,
    /// and the call's exact list cost beside its `span.model_request_end`.
    pub(super) engine: Vec<(EventId, Value)>,
}

/// What the thread's log says about the reply this call may continue.
pub(super) struct Prior<'a> {
    /// The text so far of the reply this call continues; empty when it
    /// continues none.
    pub(super) earlier: String,
    /// What the loop kept beside the log's events.
    pub(super) kept: &'a Kept,
}

/// One model call, as the reply's events need it.
pub(super) struct Call<'a> {
    pub(super) turn: &'a Turn,
    /// The call's `span.model_request_start`.
    pub(super) start: &'a EventId,
    pub(super) tools: &'a Toolbox,
    /// Keep the session running while its worker runs built-in calls.
    pub(super) cloud: bool,
    /// Events for this thread arrived during the call, which its next call takes.
    pub(super) more: bool,
    pub(super) session: &'a Session,
    pub(super) log: &'a [Event],
    /// The outcome round the call grades, for the grader's thread.
    pub(super) grading: Option<&'a Outcome>,
    /// Serve the reply's thinking summary on `agent.thinking`
    /// (`AGENTD_THINKING_DISPLAY=summarized`); live serves none.
    pub(super) show_thinking: bool,
    /// A reply cut off at the output cap is continued by the next call;
    /// `false` once the turn has made all the continuations it may.
    pub(super) continues: bool,
    /// The text so far of the reply this call continues, which a grade
    /// continued across calls starts with.
    pub(super) earlier: &'a str,
}

/// The reply's events, and how the step ends.
pub(super) fn led(c: &Call<'_>, r: &ModelResponse) -> Led {
    let (turn, start, tools, cloud, more) = (c.turn, c.start, c.tools, c.cloud, c.more);
    // A reply cut off at the output cap keeps what it finished: its signed
    // thinking and its text. A call it cut off did not run, and its model
    // makes it again in the call that continues it.
    let cut = r.stop == StopKind::MaxTokens;
    let (mut events, mut engine) = (Vec::new(), Vec::new());
    if r.thought {
        let blocks: Vec<&Block> = r
            .content
            .iter()
            .filter(|b| match b {
                Block::Thinking { signature, .. } => !cut || !signature.is_empty(),
                Block::RedactedThinking { .. } => true,
                _ => false,
            })
            .collect();
        let content = c
            .show_thinking
            .then(|| Some(summary(&blocks)).filter(|s| !s.is_empty()).or_else(|| r.reasoning.clone()))
            .flatten();
        let thinking = turn.event(AgentEvent::Thinking { content });
        engine.extend((!blocks.is_empty()).then(|| (thinking.id.clone(), json!({ "thinking": blocks }))));
        events.push(thinking);
    }
    let text: Vec<ContentBlock> = r
        .content
        .iter()
        .filter_map(|b| match b {
            Block::Text { text } if !text.is_empty() => Some(ContentBlock::text(text.clone())),
            _ => None,
        })
        .collect();
    if !text.is_empty() {
        events.push(turn.event(AgentEvent::Message { content: text }));
    }
    // As on live: the reply's calls, its end, then what the calls lead to.
    let (mut calls, mut after) = (Vec::new(), Vec::new());
    let (mut waiting, mut parked, mut unknown) = (Vec::new(), false, false);
    let mut evaluation = None;
    for (_, name, input) in r.tool_uses().filter(|_| !cut) {
        let call = match tools.disposition(name) {
            Some(Disposition::Custom) => {
                turn.event(AgentEvent::CustomToolUse { name: name.to_owned(), input: input.clone() })
            }
            Some(Disposition::Ask { evaluation }) => turn.event(AgentEvent::ToolUse {
                name: name.to_owned(),
                input: input.clone(),
                evaluated_permission: Some("ask".into()),
                evaluation: Some(evaluation.clone()),
            }),
            Some(Disposition::Allow { evaluation }) => turn.event(AgentEvent::ToolUse {
                name: name.to_owned(),
                input: input.clone(),
                evaluated_permission: Some("allow".into()),
                evaluation: evaluation.clone(),
            }),
            Some(Disposition::Mcp { server, tool, ask, evaluation }) => {
                let call = turn.event(AgentEvent::McpToolUse {
                    mcp_server_name: server.clone(),
                    name: tool.clone(),
                    input: input.clone(),
                    evaluated_permission: Some(
                        match ask {
                            true => "ask",
                            false => "allow",
                        }
                        .into(),
                    ),
                    evaluation: evaluation.clone(),
                });
                // An allowed call runs in the next step, before the model is called again (MC-24).
                match ask {
                    true => waiting.push(call.id.clone()),
                    false => unknown = true,
                }
                calls.push(call);
                continue;
            }
            Some(Disposition::Delegate) => {
                unknown = true;
                let (call, led): (Vec<Event>, Vec<Event>) =
                    super::team::delegate(turn, c.session, c.log, name, input)
                        .into_iter()
                        .partition(|e| matches!(e.payload, EventPayload::Agent(AgentEvent::ToolUse { .. })));
                calls.extend(call);
                // Kept beside each send: whether it opened its thread, so a
                // replay after compaction still tells a start from a follow-up.
                for (k, sent) in led.iter().enumerate().filter(|(_, e)| super::status::is_send(e)) {
                    let opened = k
                        .checked_sub(1)
                        .and_then(|p| led.get(p))
                        .is_some_and(|c| super::status::opens(c, sent));
                    engine.push((sent.id.clone(), json!({ "opened": opened })));
                }
                after.extend(led);
                continue;
            }
            None => {
                unknown = true;
                let call = turn.event(AgentEvent::ToolUse {
                    name: name.to_owned(),
                    input: input.clone(),
                    evaluated_permission: Some("allow".into()),
                    evaluation: None,
                });
                after.push(turn.event(AgentEvent::ToolResult {
                    tool_use_id: call.id.clone(),
                    content: vec![ContentBlock::text(format!("Unknown tool `{name}`."))],
                    is_error: true,
                }));
                calls.push(call);
                continue;
            }
        };
        let for_worker = matches!(tools.disposition(name), Some(Disposition::Allow { .. }));
        parked |= for_worker;
        if !for_worker || !cloud {
            waiting.push(call.id.clone());
        }
        calls.push(call);
    }
    // A grader grades in its reply's text, with no tool call.
    let said = r.content.iter().filter_map(|b| match b {
        Block::Text { text } => Some(text.as_str()),
        _ => None,
    });
    let grade = c.grading.filter(|_| calls.is_empty() && !cut).zip(grade::graded(&format!(
        "{}{}",
        c.earlier,
        said.collect::<Vec<_>>().join("\n")
    )));
    if let Some((outcome, grade)) = grade {
        let primary = Thread::primary(c.session).turn();
        let (end, eval) = grade::verdict(&primary, outcome, &grade, r.usage.clone());
        after.push(end);
        evaluation = Some(eval);
        unknown = true;
    }
    events.extend(calls);
    let end = turn.event(SpanEvent::ModelRequestEnd {
        model_request_start_id: start.clone(),
        is_error: false,
        // agentd asks every call at standard speed.
        model_usage: SpanModelUsage { tokens: r.usage.clone(), speed: Some(ModelSpeed::Standard) },
    });
    let mut kept = usage::nanos(r).map(usage::kept);
    // Marks the call the next one continues: the conversation asks its model
    // to go on after it, and the turn counts it against its continuations.
    if cut && c.continues {
        let k = kept.get_or_insert_with(|| json!({}));
        crate::json::set(k, CONTINUED, Value::Bool(true));
    }
    engine.extend(kept.map(|k| (end.id.clone(), k)));
    events.push(end);
    events.extend(after);
    // The turn goes on with the call that continues the reply; at its last
    // continuation the step stops it (`step.rs`).
    if cut {
        let end = match c.continues {
            true => StepEnd::Again,
            false => StepEnd::Done,
        };
        return Led { events, end, idle: None, evaluation, engine };
    }
    let end = match (parked, unknown || more) {
        (true, _) => StepEnd::Requeue,
        (false, true) => StepEnd::Again,
        (false, false) => StepEnd::Done,
    };
    let idle = match (waiting.is_empty(), parked || unknown || more) {
        (false, _) => Some(StopReason::RequiresAction { event_ids: waiting }),
        (true, false) => Some(StopReason::EndTurn {}),
        (true, true) => None,
    };
    Led { events, end, idle, evaluation, engine }
}

/// The readable text of a reply's thinking blocks, a paragraph each; a
/// redacted block has none.
fn summary(blocks: &[&Block]) -> String {
    let texts: Vec<&str> = blocks
        .iter()
        .filter_map(|b| match b {
            Block::Thinking { thinking, .. } if !thinking.trim().is_empty() => Some(thinking.trim()),
            _ => None,
        })
        .collect();
    texts.join("\n\n")
}
