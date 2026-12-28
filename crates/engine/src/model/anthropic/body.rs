//! The Messages API request body, which InvokeModel takes for Bedrock's
//! Anthropic models too.

use serde_json::{Value, json};

use crate::model::{Block, CompactionMode, Message, ModelRequest, Role, compactions_as_text};

/// The request body. The system prompt, the tool list and the newest message
/// carry cache breakpoints, so each step of a loop reads the conversation so
/// far from the prompt cache. The agent's effort is not sent: the Messages
/// API takes it only for some models, and refuses the request for the rest.
pub fn body(req: &ModelRequest) -> Value {
    let sent = match req.compaction_blocks {
        true => req.messages.clone(),
        false => compactions_as_text(&req.messages),
    };
    let mut messages: Vec<Value> = sent.iter().map(message).collect();
    if let Some(last) = messages
        .last_mut()
        .and_then(|m| m.get_mut("content"))
        .and_then(Value::as_array_mut)
        .and_then(|c| c.last_mut())
    {
        crate::json::set(last, "cache_control", json!({"type": "ephemeral"}));
    }
    if let Some(handoff) = req.compact.as_ref().filter(|c| c.mode == CompactionMode::Handoff) {
        messages.push(json!({"role": "user", "content": [{"type": "text", "text": handoff.instructions}]}));
    }
    let mut body = json!({
        "model": req.model,
        "max_tokens": req.max_tokens,
        "messages": messages,
        "metadata": {"user_id": req.end_user},
    });
    if let Some(thinking) = thinking(&req.model, req.max_tokens, req.summarized_thinking) {
        crate::json::set(&mut body, "thinking", thinking);
    }
    // The API refuses an empty system text block, and a cache mark on one.
    if !req.system.is_empty() {
        let system = json!([{"type": "text", "text": req.system, "cache_control": {"type": "ephemeral"}}]);
        crate::json::set(&mut body, "system", system);
    }
    let mut tools: Vec<Value> = req
        .tools
        .iter()
        .map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.input_schema}))
        .collect();
    if let Some(last) = tools.last_mut() {
        crate::json::set(last, "cache_control", json!({"type": "ephemeral"}));
    }
    if !tools.is_empty() {
        crate::json::set(&mut body, "tools", Value::Array(tools));
    }
    if let Some(compact) = req.compact.as_ref().filter(|c| c.mode == CompactionMode::Provider) {
        let compaction = json!({"type": "summarize", "instructions": compact.instructions});
        crate::json::set(&mut body, "compaction", compaction);
    }
    body
}

/// Whether `req` asks for the provider's compaction or sends a compaction
/// block as one, which takes [`super::COMPACTION_BETA`].
pub fn compacts(req: &ModelRequest) -> bool {
    req.compact.as_ref().is_some_and(|c| c.mode == CompactionMode::Provider) || sends_block(req)
}

/// Whether `req` sends a compaction block as one.
pub fn sends_block(req: &ModelRequest) -> bool {
    let mut blocks = req.messages.iter().flat_map(|m| &m.content);
    req.compaction_blocks && blocks.any(|b| matches!(b, Block::Compaction { .. }))
}

/// The models that take a fixed thinking budget; every later one thinks adaptively.
const BUDGETED: [&str; 3] = ["claude-haiku-4-5", "claude-sonnet-4-5", "claude-opus-4-5"];

/// The request's `thinking`: adaptive, or for an older model a budget of a
/// quarter of the output cap, at least the API's minimum of 1024 tokens and
/// below the cap, so none when the cap leaves no room. `summarized` asks an
/// adaptive model for a readable summary of its thinking, which it otherwise
/// leaves empty; a budgeted model returns one already.
fn thinking(model: &str, max_tokens: u32, summarized: bool) -> Option<Value> {
    let budget = (max_tokens / 4).max(1024);
    match BUDGETED.iter().any(|m| model.starts_with(m)) {
        true => (budget < max_tokens).then(|| json!({"type": "enabled", "budget_tokens": budget})),
        false if summarized => Some(json!({"type": "adaptive", "display": "summarized"})),
        false => Some(json!({"type": "adaptive"})),
    }
}

fn message(m: &Message) -> Value {
    let role = match m.role {
        Role::User => "user",
        Role::Assistant => "assistant",
    };
    let content: Vec<Value> = m
        .content
        .iter()
        .map(|b| match b {
            Block::Text { text } => json!({"type": "text", "text": text}),
            Block::ToolUse { id, name, input } => {
                json!({"type": "tool_use", "id": id, "name": name, "input": input})
            }
            Block::Thinking { thinking, signature } => {
                json!({"type": "thinking", "thinking": thinking, "signature": signature})
            }
            Block::RedactedThinking { data } => json!({"type": "redacted_thinking", "data": data}),
            Block::Compaction { content, signature } => {
                json!({"type": "compaction", "content": content, "signature": signature})
            }
            Block::ToolResult { tool_use_id, content, is_error } => json!({
                "type": "tool_result", "tool_use_id": tool_use_id,
                "content": [{"type": "text", "text": output(content)}], "is_error": is_error,
            }),
        })
        .collect();
    json!({"role": role, "content": content})
}

/// A tool's output as a model takes it: a blank text block is refused.
#[must_use]
pub fn output(content: &str) -> &str {
    match content.trim().is_empty() {
        true => "(no output)",
        false => content,
    }
}
