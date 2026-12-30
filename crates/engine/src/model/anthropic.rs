//! The Anthropic Messages API client.

use serde_json::Value;

use super::http::json;
use super::{Block, Limits, ModelError, ModelRequest, ModelResponse, NativeModelClient, StopKind};

pub use body::{body, compacts, output, sends_block};

/// The Messages API version header every request sends.
const API_VERSION: &str = "2023-06-01";
/// The beta a compaction request, and every request carrying its block, sends.
pub const COMPACTION_BETA: &str = "compact-2026-09-04";

/// A `ModelClient` over `POST /v1/messages`.
#[derive(Debug, Clone)]
pub struct AnthropicModel {
    http: reqwest::Client,
    api_key: String,
    base_url: String,
}

impl AnthropicModel {
    /// Call `base_url` (normally `https://api.anthropic.com`) with `api_key`.
    pub fn new(http: reqwest::Client, api_key: impl Into<String>, base_url: impl Into<String>) -> Self {
        Self { http, api_key: api_key.into(), base_url: base_url.into() }
    }

    /// A GET of `path` with the API's headers.
    pub(super) fn get(&self, path: &str) -> reqwest::RequestBuilder {
        self.http
            .get(format!("{}{path}", self.base_url.trim_end_matches('/')))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION)
    }
}

/// Read a Messages API response, whose cost the router works out. One with no
/// `content` list is not a reply: a gateway's own page can be JSON too.
pub fn parse(v: &Value) -> Result<ModelResponse, ModelError> {
    let Some(blocks) = crate::json::at(v, "/content").as_array() else {
        let error = ModelError::retryable("parse_error", "the reply has no `content` list");
        return Err(error.about(&v.to_string()));
    };
    let mut content = Vec::new();
    let mut thought = false;
    for block in blocks {
        match crate::json::at(block, "/type").as_str() {
            Some("text") => {
                content.push(Block::text(crate::json::at(block, "/text").as_str().unwrap_or_default()))
            }
            Some("tool_use") => content.push(Block::ToolUse {
                id: crate::json::at(block, "/id").as_str().unwrap_or_default().to_owned(),
                name: crate::json::at(block, "/name").as_str().unwrap_or_default().to_owned(),
                input: crate::json::at(block, "/input").clone(),
            }),
            Some("compaction") => content.extend(serde_json::from_value::<Block>(block.clone()).ok()),
            Some("thinking" | "redacted_thinking") => {
                thought = true;
                content.extend(serde_json::from_value::<Block>(block.clone()).ok());
            }
            _ => {}
        }
    }
    let finish = crate::json::at(v, "/stop_reason").as_str();
    let stop = match finish {
        Some("tool_use") => StopKind::ToolUse,
        Some("max_tokens") => StopKind::MaxTokens,
        Some("compaction") => StopKind::Compaction,
        Some("model_context_window_exceeded") => StopKind::ContextFull,
        _ => StopKind::EndTurn,
    };
    let usage = usage::read(crate::json::at(v, "/usage"));
    let finish = finish.map(str::to_owned);
    Ok(ModelResponse { content, stop, finish, usage, thought, ..ModelResponse::default() })
}

impl NativeModelClient for AnthropicModel {
    #[tracing::instrument(skip_all, name = "engine.model::anthropic::complete", err(Debug, level = "debug"))]
    async fn complete(&self, req: ModelRequest) -> Result<ModelResponse, ModelError> {
        let resp = self
            .http
            .post(format!("{}/v1/messages", self.base_url.trim_end_matches('/')))
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", API_VERSION);
        let resp = match compacts(&req) {
            true => resp.header("anthropic-beta", COMPACTION_BETA),
            false => resp,
        };
        parse(&json(resp.json(&body(&req))).await?)
    }

    #[tracing::instrument(skip_all, name = "engine.model::anthropic::limits", err(Debug, level = "debug"))]
    async fn limits(&self, model: &str) -> Result<Limits, ModelError> {
        self.read_limits(model).await
    }
}

mod body;
mod usage;

#[cfg(test)]
mod tests;
