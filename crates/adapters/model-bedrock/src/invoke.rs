//! Anthropic's models: InvokeModel with the Messages API's request body.

use aws_sdk_bedrockruntime::Client;
use aws_sdk_bedrockruntime::primitives::Blob;
use engine::model::anthropic::{self, COMPACTION_BETA, compacts};
use engine::model::{ModelError, ModelRequest, ModelResponse};
use serde_json::{Value, json};
use shared::ports::BoxFuture;
use shared::route::anthropic_name;

use crate::BedrockApi;
use crate::failure::Attempt;
use crate::kinds::Kinds;

/// The body's `anthropic_version` on Bedrock.
const VERSION: &str = "bedrock-2023-05-31";

pub(crate) struct InvokeApi;

impl BedrockApi for InvokeApi {
    fn serves(&self, id: &str) -> bool {
        anthropic_name(id).is_some()
    }

    fn call<'a>(
        &'a self,
        client: &'a Client,
        req: &'a ModelRequest,
    ) -> BoxFuture<'a, Result<ModelResponse, ModelError>> {
        Box::pin(async move {
            let attempt = Attempt::new(&req.model, "invoke");
            let body = body(req);
            tracing::debug!(
                route = "bedrock", api = attempt.api, model = attempt.model, sent = %Kinds::sent_in(&body),
                left_out = "",
                "bedrock: a request"
            );
            let call = client.invoke_model().model_id(&req.model).content_type("application/json");
            let call = call.accept("application/json").body(Blob::new(body.to_string()));
            let call = call.customize().interceptor(attempt.headers.clone());
            let reply = call.send().await.map_err(|e| attempt.failed(&e))?;
            let body = reply.body().as_ref();
            let reply: Value = serde_json::from_slice(body).map_err(|e| {
                let error = ModelError::retryable("parse_error", e.to_string());
                attempt.unusable(error.about(&String::from_utf8_lossy(body)))
            })?;
            anthropic::parse(&reply).map_err(|e| attempt.unusable(e))
        })
    }
}

/// The Messages API's body as InvokeModel takes it: the model is in the path,
/// and the version and betas are in the body.
fn body(req: &ModelRequest) -> Value {
    let name = anthropic_name(&req.model).unwrap_or(&req.model);
    let mut body = anthropic::body(&ModelRequest { model: name.to_owned(), ..req.clone() });
    let Some(fields) = body.as_object_mut() else { return body };
    fields.remove("model");
    fields.remove("metadata");
    fields.insert("anthropic_version".into(), VERSION.into());
    if compacts(req) {
        fields.insert("anthropic_beta".into(), json!([COMPACTION_BETA]));
    }
    body
}

#[cfg(test)]
mod tests;
