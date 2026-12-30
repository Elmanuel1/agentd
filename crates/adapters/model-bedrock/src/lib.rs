//! model-bedrock: the loop's models on Amazon Bedrock, through AWS's own SDK.
//! Anthropic models go to InvokeModel with the Anthropic request body; every
//! other vendor's go to Converse. The SDK signs with the AWS default chain's
//! credentials; the loop owns the retries and the deadline.

#![forbid(unsafe_code)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

use aws_sdk_bedrockruntime::Client;
use engine::model::anthropic::sends_block;
use engine::model::{Limits, ModelError, ModelRequest, ModelResponse, NativeModelClient};
use shared::ports::BoxFuture;
use shared::prices::{lists, reads};

mod answered;
mod connect;
mod converse;
mod failure;
mod invoke;
mod kinds;
mod start;

pub use connect::BedrockConfig;

/// One of Bedrock's inference APIs.
trait BedrockApi: Send + Sync {
    /// Whether it serves the Bedrock model `id`.
    fn serves(&self, id: &str) -> bool;
    /// Send `req` and read the reply.
    fn call<'a>(
        &'a self,
        client: &'a Client,
        req: &'a ModelRequest,
    ) -> BoxFuture<'a, Result<ModelResponse, ModelError>>;
}

/// The APIs in the order they are asked; Converse serves whatever is left.
static APIS: [&dyn BedrockApi; 2] = [&invoke::InvokeApi, &converse::ConverseApi];

/// A `ModelClient` over Amazon Bedrock in one region.
#[derive(Clone)]
pub struct BedrockModel {
    client: Client,
    region: String,
    endpoint: Option<String>,
}

impl std::fmt::Debug for BedrockModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BedrockModel")
            .field("region", &self.region)
            .field("endpoint", &self.endpoint.as_deref().map(aws_common::authority))
            .finish_non_exhaustive()
    }
}

impl NativeModelClient for BedrockModel {
    #[tracing::instrument(skip_all, name = "model.bedrock.complete", err(Debug, level = "debug"))]
    async fn complete(&self, mut req: ModelRequest) -> Result<ModelResponse, ModelError> {
        let unserved = || ModelError::fatal("not_served", format!("no Bedrock API serves `{}`", req.model));
        let api = APIS.into_iter().find(|api| api.serves(&req.model)).ok_or_else(unserved)?;
        let answer = api.call(&self.client, &req).await;
        let refused = answer.as_ref().is_err_and(ModelError::refuses_request);
        if !refused || req.compact.is_some() || !sends_block(&req) {
            return answer;
        }
        // The model does not take the thread's signed summary: it goes as text.
        req.compaction_blocks = false;
        api.call(&self.client, &req).await
    }

    #[tracing::instrument(skip_all, name = "model.bedrock.limits", err(Debug, level = "debug"))]
    async fn limits(&self, model: &str) -> Result<Limits, ModelError> {
        let mut listed = lists();
        if listed.models.is_none() {
            reads::due().await;
            listed = lists();
        }
        let Some(models) = listed.models else {
            let message = format!("the model list with the limits of `{model}` has not been read yet");
            return Err(ModelError::retryable("no_window", message).wait(Some(reads::next())));
        };
        let listed = models.bedrock(model);
        let window = listed.and_then(|l| l.window).ok_or_else(|| {
            ModelError::fatal("no_window", format!("the model list has no context window for `{model}`"))
        })?;
        Ok(Limits { window, max_output: listed.and_then(|l| l.max_output) })
    }
}

#[cfg(test)]
mod tests;
