use std::time::Duration;

use sessions::events::ModelUsage;
use shared::prices::Feed;

use super::*;
use crate::model::ErrorClass;

const NOVA: &str = "bedrock/amazon.nova-pro-v1:0";

/// Answers every call with fixed usage, and a cost of its own.
struct Answers;

impl NativeModelClient for Answers {
    async fn complete(&self, req: ModelRequest) -> Result<ModelResponse, ModelError> {
        let usage = ModelUsage { input_tokens: 1_000, output_tokens: 100, ..ModelUsage::default() };
        Ok(ModelResponse { usage, cost: Some(9.0), ..ModelResponse::text(req.model) })
    }

    async fn limits(&self, _: &str, _: Duration) -> Result<Limits, ModelError> {
        Err(ModelError::fatal("no_window", "none"))
    }
}

fn request(model: &str, budgeted: bool) -> ModelRequest {
    ModelRequest { model: model.into(), budgeted, ..ModelRequest::default() }
}

fn router() -> ModelRouter {
    let answers: Arc<dyn ModelClient> = Arc::new(Answers);
    let clients: Vec<(&'static dyn ModelRoute, Arc<dyn ModelClient>)> =
        vec![(&AnthropicRoute, answers.clone()), (&OpenRouterRoute, answers.clone())];
    ModelRouter { clients }.with_bedrock(answers)
}

#[test]
fn e4_a_model_whose_provider_is_off_fails_for_good_naming_both() {
    let router = ModelRouter::from_config(&ProviderConfig::default()).unwrap();
    for (model, provider) in [
        ("claude-haiku-4-5", "Anthropic"),
        ("openrouter/openai/gpt-6-luna", "OpenAI-compatible"),
        (NOVA, "Amazon Bedrock"),
    ] {
        let error = router.pick(model).err().unwrap();
        assert_eq!(error.class, ErrorClass::Fatal);
        assert_eq!(error.message, format!("no {provider} provider is configured for model `{model}`"));
    }
    assert!(router.pick("openai/gpt-6-luna").err().unwrap().message.contains("no provider serves"));
}

#[tokio::test]
async fn each_id_is_sent_without_its_prefix_and_a_listed_model_is_priced_by_the_id_requested() {
    test_support::install_prices();
    let call = async |model: &str| ModelClient::complete(&router(), request(model, true)).await.unwrap();
    let nova = call(NOVA).await;
    assert_eq!(nova.content, ModelResponse::text("amazon.nova-pro-v1:0").content);
    assert!((nova.cost.unwrap() - (0.0008 + 0.00032)).abs() < 1e-12, "{:?}", nova.cost);
    let haiku = call("claude-haiku-4-5-20251001").await;
    assert!((haiku.cost.unwrap() - (0.001 + 0.0005)).abs() < 1e-12, "{:?}", haiku.cost);
    let luna = call("openrouter/openai/gpt-6-luna").await;
    assert_eq!(luna.content, ModelResponse::text("openai/gpt-6-luna").content);
    assert_eq!(luna.cost, Some(9.0), "E141: the provider's own cost");
}

#[tokio::test]
async fn e67_a_budgeted_call_the_list_does_not_price_is_not_made() {
    test_support::install_prices();
    let unlisted = "bedrock/amazon.unlisted-v1:0";
    let error = ModelClient::complete(&router(), request(unlisted, true)).await.unwrap_err();
    assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Fatal, "unpriced"));
    assert!(error.message.contains(unlisted));
    assert_eq!(ModelClient::complete(&router(), request(unlisted, false)).await.unwrap().cost, None);
}

#[test]
fn e39_e41_e131_before_a_list_is_read_a_budgeted_call_waits_for_the_next_read() {
    reads::ended(Duration::from_secs(60));
    let error = priced(&BedrockRoute, NOVA, &Lists::default()).unwrap_err();
    assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Retryable, "unpriced"));
    let wait = error.after.unwrap();
    assert!(wait > Duration::from_secs(50) && wait <= Duration::from_secs(60), "{wait:?}");
    let read = Lists { models: Some(Arc::new(Feed::default())), openrouter: None };
    assert_eq!(priced(&AnthropicRoute, "claude-opus-5-5", &read).unwrap_err().class, ErrorClass::Fatal);
    priced(&OpenRouterRoute, "openrouter/openai/gpt-6-luna", &Lists::default()).unwrap();
}
