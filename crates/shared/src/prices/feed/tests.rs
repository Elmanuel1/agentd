use super::*;
use serde_json::json;

const PINNED: &str = include_str!("../../../../../conformance/fixtures/model-prices.json");

fn pinned(region: Option<&str>) -> Feed {
    Feed::parse(&serde_json::from_str(PINNED).unwrap(), region)
}

#[test]
fn e7_only_anthropic_entries_and_bedrock_chat_entries_are_held() {
    let rates = json!({"input_cost_per_token": 1e-06, "output_cost_per_token": 2e-06});
    let entry = |provider: &str, mode: &str| {
        let mut e = rates.clone();
        e["litellm_provider"] = json!(provider);
        e["mode"] = json!(mode);
        e
    };
    let feed = Feed::parse(
        &json!({
            "sample_spec": {"mode": "one of: chat, embedding"},
            "claude-opus-5-5": entry("anthropic", "chat"),
            "amazon.nova-pro-v1:0": entry("bedrock_converse", "chat"),
            "amazon.titan-embed-text-v2:0": entry("bedrock", "embedding"),
            "bedrock_mantle/openai.gpt-oss-120b": entry("bedrock_mantle", "chat"),
            "bedrock/invoke/anthropic.claude-3-5-sonnet-20240620-v1:0": entry("bedrock", "chat"),
            "gpt-6-luna": entry("openai", "chat"),
        }),
        Some("invoke-1"),
    );
    assert_eq!(feed.counts(), (1, 1));
    assert!(feed.anthropic("claude-opus-5-5").is_some() && feed.bedrock("amazon.nova-pro-v1:0").is_some());
}

#[test]
fn e9_e10_a_list_is_kept_when_it_prices_a_model_of_either_kind() {
    let bedrock = json!({"amazon.nova-pro-v1:0": {"litellm_provider": "bedrock", "mode": "chat",
        "input_cost_per_token": 8e-07, "output_cost_per_token": 3.2e-06}});
    assert!(!Feed::parse(&bedrock, None).is_empty(), "a Bedrock-only copy");
    let unpriced = json!({"claude-opus-5-5": {"litellm_provider": "anthropic", "mode": "chat"}});
    assert!(Feed::parse(&unpriced, None).is_empty());
    let openrouter =
        json!({"data": [{"id": "anthropic/claude-haiku-4.5", "pricing": {"prompt": "0.000001"}}]});
    assert!(Feed::parse(&openrouter, None).is_empty());
}

#[test]
fn e136_an_entry_whose_rate_does_not_parse_keeps_its_limits() {
    let feed = Feed::parse(
        &json!({"a.b": {"litellm_provider": "bedrock", "mode": "chat", "max_input_tokens": 1000,
            "input_cost_per_token": "n/a", "output_cost_per_token": 1e-06}}),
        None,
    );
    let listed = feed.bedrock("a.b").unwrap();
    assert_eq!((listed.window, listed.price(0)), (Some(1000), None));
}

#[test]
fn e106_the_deployment_s_regional_entry_wins_over_the_plain_one() {
    let input = |region: Option<&str>| {
        let feed = pinned(region);
        feed.bedrock("deepseek.v3.2").unwrap().price(0).unwrap().input
    };
    assert_eq!(input(Some("eu-north-1")), 740);
    assert_eq!(input(None), 620);
    assert_eq!(input(Some("eu-west-1")), 620);
}

#[test]
fn e107_e108_a_prefixed_key_is_the_plain_entry_of_an_id_with_no_key_of_its_own() {
    for region in [Some("us-east-1"), Some("eu-west-1"), None] {
        let feed = pinned(region);
        let listed = feed.bedrock("moonshotai.kimi-k2-thinking").unwrap();
        assert_eq!(listed.window, Some(262_144), "{region:?}");
        assert!(listed.price(0).is_some());
    }
}

#[test]
fn e114_e137_the_pinned_list_prices_haiku_5_5_by_prompt_size() {
    let feed = pinned(None);
    for listed in [
        feed.anthropic("claude-haiku-5-5").unwrap(),
        feed.bedrock("global.anthropic.claude-haiku-5-5").unwrap(),
    ] {
        let base = Price { input: 100, cache_write: 125, cache_read: 10, output: 500 };
        let long = Price { input: 500, cache_write: 625, cache_read: 50, output: 2_500 };
        assert_eq!(listed.price(100_000), Some(base));
        assert_eq!(listed.price(100_001), Some(long));
    }
}

#[test]
fn e38_e91_e92_a_bedrock_id_prices_at_its_own_entry() {
    let feed = pinned(None);
    let price = |id: &str| feed.bedrock(id).unwrap().price(0).unwrap();
    assert_eq!(price("us.anthropic.claude-opus-5-5").input, 4_400);
    let nova = price("us.amazon.nova-pro-v1:0");
    assert_eq!((nova.cache_write, nova.cache_read), (0, 200));
    assert_eq!(price("global.amazon.ergo-1.0").cache_write, 1_250);
}
