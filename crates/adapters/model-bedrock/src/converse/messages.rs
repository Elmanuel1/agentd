//! The conversation as Converse takes it: roles that alternate and start with
//! the user, no blank block, and nothing only an Anthropic model reads.

use aws_sdk_bedrockruntime::types::{
    ContentBlock, ConversationRole, Message as SdkMessage, ToolResultBlock, ToolResultContentBlock,
    ToolResultStatus, ToolUseBlock,
};
use engine::model::anthropic::output;
use engine::model::{Block, Message, ModelError, ModelRequest, Role, compactions_as_text};

use super::cache::{self, CachePoints, is_family};
use super::{document, unbuildable};
use crate::kinds::Kinds;

/// Stands for the calls a compaction dropped from the front of a thread.
const OMITTED: &str = "(earlier messages omitted)";

/// Converse's messages, and how many blocks of each kind went and stayed.
pub(super) struct Messages {
    pub(super) messages: Vec<SdkMessage>,
    pub(super) sent: Kinds,
    pub(super) left_out: Kinds,
}

pub(super) fn messages(req: &ModelRequest, points: &CachePoints) -> Result<Messages, ModelError> {
    let mut thread = compactions_as_text(&req.messages);
    if let Some(handoff) = &req.compact {
        thread.push(Message { role: Role::User, content: vec![Block::text(handoff.instructions.clone())] });
    }
    let mut left_out = Kinds::default();
    let mut merged: Vec<(Role, Vec<ContentBlock>)> = Vec::new();
    for (at, message) in thread.iter().enumerate() {
        let mut blocks = Vec::new();
        for block in &message.content {
            match convert(block, req)? {
                Some(converted) => blocks.push(converted),
                None => left_out.count(block),
            }
        }
        if blocks.is_empty() {
            continue;
        }
        if points.messages.contains(&at) {
            blocks.push(ContentBlock::CachePoint(cache::point()?));
        }
        match merged.last_mut() {
            Some((role, last)) if *role == message.role => last.extend(blocks),
            _ => merged.push((message.role, blocks)),
        }
    }
    if merged.first().is_some_and(|(role, _)| *role == Role::Assistant) {
        merged.insert(0, (Role::User, vec![ContentBlock::Text(OMITTED.into())]));
    }
    let sent = sent(merged.iter().flat_map(|(_, blocks)| blocks));
    let build = |(role, blocks): (Role, Vec<ContentBlock>)| {
        let role = match role {
            Role::User => ConversationRole::User,
            Role::Assistant => ConversationRole::Assistant,
        };
        SdkMessage::builder().role(role).set_content(Some(blocks)).build().map_err(unbuildable)
    };
    let messages = merged.into_iter().map(build).collect::<Result<_, _>>()?;
    Ok(Messages { messages, sent, left_out })
}

/// The blocks of each kind that go, cache points aside.
fn sent<'a>(blocks: impl Iterator<Item = &'a ContentBlock>) -> Kinds {
    let mut kinds = Kinds::default();
    for block in blocks {
        match block {
            ContentBlock::Text(_) => kinds.add("text"),
            ContentBlock::ToolUse(_) => kinds.add("tool_use"),
            ContentBlock::ToolResult(_) => kinds.add("tool_result"),
            _ => {}
        }
    }
    kinds
}

/// `block` as Converse takes it; `None` for one it is not sent.
fn convert(block: &Block, req: &ModelRequest) -> Result<Option<ContentBlock>, ModelError> {
    // Converse refuses tool blocks in a request that offers no tools.
    let as_text = req.tools.is_empty();
    Ok(match block {
        Block::Text { text } => Some(text).filter(|t| !t.trim().is_empty()).cloned().map(ContentBlock::Text),
        Block::ToolUse { name, input, .. } if as_text => {
            Some(ContentBlock::Text(format!("Called the tool `{name}` with {input}")))
        }
        Block::ToolResult { content, is_error, .. } if as_text => {
            let failed = if *is_error { "Error: " } else { "" };
            Some(ContentBlock::Text(format!("The tool returned: {failed}{}", output(content))))
        }
        Block::ToolUse { id, name, input } => {
            let call = ToolUseBlock::builder().tool_use_id(id).name(name).input(document::from_json(input));
            Some(ContentBlock::ToolUse(call.build().map_err(unbuildable)?))
        }
        Block::ToolResult { tool_use_id, content, is_error } => {
            // Of the Converse models, only Nova takes a result's `status`.
            let status = *is_error && is_family(&req.model, "amazon.nova");
            let text = match *is_error && !status {
                true => format!("Error: {}", output(content)),
                false => output(content).to_owned(),
            };
            let result = ToolResultBlock::builder()
                .tool_use_id(tool_use_id)
                .content(ToolResultContentBlock::Text(text))
                .set_status(status.then_some(ToolResultStatus::Error));
            Some(ContentBlock::ToolResult(result.build().map_err(unbuildable)?))
        }
        Block::Thinking { .. } | Block::RedactedThinking { .. } | Block::Compaction { .. } => None,
    })
}
