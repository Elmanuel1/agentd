//! Each model's limits, read from its provider's model list (C4): the
//! Messages API's `GET /v1/models/{id}` `max_input_tokens` and `max_tokens`,
//! and an OpenAI-compatible list's `context_length` and
//! `top_provider.max_completion_tokens` (OpenRouter's `GET /models`).

use serde_json::Value;

use super::anthropic::AnthropicModel;
use super::http::json;
use super::openai::OpenAiCompatModel;
use super::retry::LIMITS_READ;
use super::{Limits, ModelError};

fn missing(model: &str) -> ModelError {
    ModelError::fatal("no_window", format!("the provider lists no context window for model `{model}`"))
}

/// A count of tokens at `pointer` in `v`, when it is one.
fn tokens(v: &Value, pointer: &str) -> Option<u32> {
    v.pointer(pointer).and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok())
}

impl AnthropicModel {
    /// `max_input_tokens` and `max_tokens` of `model`.
    pub(super) async fn read_limits(&self, model: &str) -> Result<Limits, ModelError> {
        let v = json(self.get(&format!("/v1/models/{model}")).timeout(LIMITS_READ)).await?;
        let window = v.get("max_input_tokens").and_then(Value::as_u64).ok_or_else(|| missing(model))?;
        Ok(Limits { window, max_output: tokens(&v, "/max_tokens") })
    }
}

impl OpenAiCompatModel {
    /// `context_length` and `top_provider.max_completion_tokens` of `model`
    /// in the provider's list.
    pub(super) async fn read_limits(&self, model: &str) -> Result<Limits, ModelError> {
        let v = json(self.get("/models").timeout(LIMITS_READ)).await?;
        let mut listed = v.get("data").and_then(Value::as_array).into_iter().flatten();
        let m = listed.find(|m| m.get("id").and_then(Value::as_str) == Some(model));
        let window =
            m.and_then(|m| m.get("context_length")).and_then(Value::as_u64).ok_or_else(|| missing(model))?;
        Ok(Limits { window, max_output: m.and_then(|m| tokens(m, "/top_provider/max_completion_tokens")) })
    }
}

#[cfg(test)]
mod tests {
    use axum::routing::get;
    use axum::{Json, Router};
    use serde_json::json;

    use crate::model::anthropic::AnthropicModel;
    use crate::model::{Limits, ModelClient, ModelRouter, ProviderConfig};

    #[tokio::test(start_paused = true)]
    async fn a_list_that_never_answers_is_given_up_after_30_seconds() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let client = AnthropicModel::new(reqwest::Client::new(), "k", base);
        let started = tokio::time::Instant::now();
        let error = client.read_limits("claude-haiku-4-5").await.unwrap_err();
        assert_eq!((error.kind.as_str(), started.elapsed().as_secs()), ("transport", 30));
    }

    #[tokio::test]
    async fn each_provider_s_list_gives_the_limits_once() {
        let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = hits.clone();
        let app = Router::new()
            .route(
                "/v1/models/claude-haiku-4-5",
                get(move || {
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    async { Json(json!({"id": "claude-haiku-4-5", "max_input_tokens": 200000, "max_tokens": 64000})) }
                }),
            )
            .route(
                "/api/v1/models",
                get(|| async {
                    Json(json!({"data": [
                        {"id": "openai/gpt-x", "context_length": 400000,
                         "top_provider": {"max_completion_tokens": 8000}},
                        {"id": "openai/gpt-y", "context_length": 100000, "top_provider": {}},
                    ]}))
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.ok() });
        let router = ModelRouter::from_config(&ProviderConfig {
            anthropic: Some(("k".into(), base.clone())),
            openai_compat: Some(("k".into(), format!("{base}/api/v1"))),
        })
        .unwrap();
        let haiku = Limits { window: 200_000, max_output: Some(64_000) };
        assert_eq!(router.limits("claude-haiku-4-5").await.unwrap(), haiku);
        assert_eq!(router.limits("claude-haiku-4-5").await.unwrap(), haiku);
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 1, "read once per process");
        let x = Limits { window: 400_000, max_output: Some(8_000) };
        assert_eq!(router.limits("openrouter/openai/gpt-x").await.unwrap(), x);
        let y = Limits { window: 100_000, max_output: None };
        assert_eq!(router.limits("openrouter/openai/gpt-y").await.unwrap(), y, "a list with no output cap");
        assert!(router.limits("openrouter/openai/unlisted").await.is_err(), "a model with no window fails");
    }
}

#[cfg(test)]
mod cap {
    use crate::model::{Limits, UNSTREAMED_MAX_TOKENS};

    #[test]
    fn a_request_s_output_cap_is_the_set_one_or_the_unstreamed_one_never_above_the_model_s() {
        let big = Limits { window: 1_000_000, max_output: Some(128_000) };
        assert_eq!(big.max_tokens(None), UNSTREAMED_MAX_TOKENS);
        assert_eq!(big.max_tokens(Some(64_000)), 64_000);
        assert_eq!(big.max_tokens(Some(500_000)), 128_000, "the model's own maximum bounds the setting");
        let small = Limits { window: 100_000, max_output: Some(8_000) };
        assert_eq!(small.max_tokens(None), 8_000, "a model below the unstreamed cap gets its own maximum");
        let unlisted = Limits { window: 100_000, max_output: None };
        assert_eq!(unlisted.max_tokens(None), UNSTREAMED_MAX_TOKENS);
        assert_eq!(unlisted.max_tokens(Some(32_000)), 32_000);
    }
}
