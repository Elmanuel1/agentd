//! A Converse reply as the loop reads one.

use aws_sdk_bedrockruntime::operation::converse::ConverseOutput as Reply;
use aws_sdk_bedrockruntime::types::{
    ContentBlock, ConverseOutput, ReasoningContentBlock, StopReason, TokenUsage,
};
use engine::model::{Block, ModelError, ModelResponse, StopKind};
use sessions::events::ModelUsage;

use super::document;

pub(super) fn read(model: &str, reply: &Reply) -> Result<ModelResponse, ModelError> {
    let finish = reply.stop_reason().as_str();
    let stop = match reply.stop_reason() {
        StopReason::EndTurn => StopKind::EndTurn,
        StopReason::ToolUse => StopKind::ToolUse,
        StopReason::MaxTokens => StopKind::MaxTokens,
        StopReason::ModelContextWindowExceeded => StopKind::ContextFull,
        StopReason::MalformedToolUse | StopReason::MalformedModelOutput => {
            let message = format!("the reply of model `{model}` stopped on `{finish}`");
            return Err(ModelError::retryable("malformed_output", message));
        }
        _ => {
            tracing::info!(model, api = "converse", stop_reason = finish, "bedrock: a reply ended the turn");
            StopKind::EndTurn
        }
    };
    let Some(ConverseOutput::Message(message)) = reply.output() else {
        let message = format!("model `{model}` answered with an output agentd does not know");
        return Err(ModelError::fatal("malformed_output", message));
    };
    let (mut content, mut reasoning) = (Vec::new(), Vec::new());
    for block in message.content() {
        match block {
            ContentBlock::Text(text) => content.push(Block::text(text)),
            ContentBlock::ToolUse(call) => content.push(Block::ToolUse {
                id: call.tool_use_id().to_owned(),
                name: call.name().to_owned(),
                input: document::to_json(call.input()),
            }),
            ContentBlock::ReasoningContent(ReasoningContentBlock::ReasoningText(text)) => {
                reasoning.push(text.text().trim().to_owned());
            }
            _ => {}
        }
    }
    reasoning.retain(|text| !text.is_empty());
    let reasoning = (!reasoning.is_empty()).then(|| reasoning.join("\n\n"));
    Ok(ModelResponse {
        content,
        stop,
        finish: Some(finish.to_owned()),
        usage: reply.usage().map(usage).unwrap_or_default(),
        thought: reasoning.is_some(),
        reasoning,
        cost: None,
    })
}

fn usage(u: &TokenUsage) -> ModelUsage {
    let tokens = |n: i32| u64::try_from(n).unwrap_or(0);
    ModelUsage {
        input_tokens: tokens(u.input_tokens()),
        output_tokens: tokens(u.output_tokens()),
        cache_read_input_tokens: u.cache_read_input_tokens().map_or(0, tokens),
        cache_creation_input_tokens: u.cache_write_input_tokens().map_or(0, tokens),
    }
}
