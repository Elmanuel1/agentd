//! Every other vendor's models: Converse.

use aws_sdk_bedrockruntime::Client;
use aws_sdk_bedrockruntime::types::{
    InferenceConfiguration, SystemContentBlock, Tool, ToolConfiguration, ToolInputSchema, ToolSpecification,
};
use engine::model::{ModelError, ModelRequest, ModelResponse, ModelTool};
use shared::ports::BoxFuture;

use crate::BedrockApi;
use crate::failure::Attempt;
use cache::CachePoints;

mod cache;
mod document;
mod messages;
mod reply;

pub(crate) struct ConverseApi;

impl BedrockApi for ConverseApi {
    fn serves(&self, _: &str) -> bool {
        true
    }

    fn call<'a>(
        &'a self,
        client: &'a Client,
        req: &'a ModelRequest,
    ) -> BoxFuture<'a, Result<ModelResponse, ModelError>> {
        Box::pin(async move {
            let attempt = Attempt::new(&req.model, "converse");
            let unusable = |e: ModelError| attempt.unusable(e);
            let points = CachePoints::of(req);
            let messages = messages::messages(req, &points).map_err(unusable)?;
            tracing::debug!(
                route = "bedrock", api = attempt.api, model = attempt.model, sent = %messages.sent,
                left_out = %messages.left_out, "bedrock: a request"
            );
            let mut call = client.converse().model_id(&req.model).set_messages(Some(messages.messages));
            for block in system(req, &points).map_err(unusable)? {
                call = call.system(block);
            }
            if let Some(tools) = tools(&req.tools, &points).map_err(unusable)? {
                call = call.tool_config(tools);
            }
            let max_tokens = i32::try_from(req.max_tokens).unwrap_or(i32::MAX);
            let config = InferenceConfiguration::builder().max_tokens(max_tokens).build();
            let call = call.inference_config(config).customize().interceptor(attempt.headers.clone());
            let reply = call.send().await.map_err(|e| attempt.failed(&e))?;
            reply::read(&req.model, &reply).map_err(unusable)
        })
    }
}

/// A block the SDK refuses to build: a bug here, not a passing failure.
fn unbuildable(e: impl std::fmt::Display) -> ModelError {
    ModelError::fatal("ConstructionFailure", e.to_string())
}

fn system(req: &ModelRequest, points: &CachePoints) -> Result<Vec<SystemContentBlock>, ModelError> {
    if req.system.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut blocks = vec![SystemContentBlock::Text(req.system.clone())];
    if points.system {
        blocks.push(SystemContentBlock::CachePoint(cache::point()?));
    }
    Ok(blocks)
}

fn tools(offered: &[ModelTool], points: &CachePoints) -> Result<Option<ToolConfiguration>, ModelError> {
    if offered.is_empty() {
        return Ok(None);
    }
    let mut config = ToolConfiguration::builder();
    for tool in offered {
        let schema = ToolInputSchema::Json(document::from_json(&tool.input_schema));
        let description = Some(tool.description.clone()).filter(|d| !d.is_empty());
        let spec = ToolSpecification::builder().name(&tool.name).set_description(description);
        config = config.tools(Tool::ToolSpec(spec.input_schema(schema).build().map_err(unbuildable)?));
    }
    if points.tools {
        config = config.tools(Tool::CachePoint(cache::point()?));
    }
    config.build().map(Some).map_err(unbuildable)
}

#[cfg(test)]
mod tests;
