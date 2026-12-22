use engine::model::{Block, Compact, CompactionMode, Message, Role};

use super::*;

const OPUS: &str = "global.anthropic.claude-opus-5-5";

fn request(model: &str) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        agent: "a".into(),
        messages: vec![Message { role: Role::User, content: vec![Block::text("hi")] }],
        max_tokens: 16_000,
        ..ModelRequest::default()
    }
}

#[test]
fn the_body_is_the_messages_api_s_with_the_version_in_it_and_no_model_or_metadata() {
    let b = body(&request(OPUS));
    assert_eq!(b["anthropic_version"], VERSION);
    assert_eq!(b["messages"][0]["content"][0]["text"], "hi");
    assert_eq!(b["max_tokens"], 16_000, "E113");
    for absent in ["model", "metadata", "anthropic_beta"] {
        assert!(b.get(absent).is_none(), "{absent}");
    }
}

#[test]
fn e45_thinking_follows_the_model_s_anthropic_name() {
    let sonnet = body(&request("us.anthropic.claude-sonnet-4-5-20250929-v1:0"));
    assert_eq!(sonnet["thinking"], json!({"type": "enabled", "budget_tokens": 4_000}));
    assert_eq!(body(&request(OPUS))["thinking"], json!({"type": "adaptive"}));
}

#[test]
fn a_provider_compaction_or_a_block_sent_as_one_carries_the_beta_and_a_handoff_none() {
    let compact = |mode| ModelRequest {
        compact: Some(Compact { mode, instructions: "sum up".into() }),
        ..request(OPUS)
    };
    let provider = body(&compact(CompactionMode::Provider));
    assert_eq!(provider["anthropic_beta"], json!([COMPACTION_BETA]));
    assert_eq!(provider["compaction"]["instructions"], "sum up");
    let handoff = body(&compact(CompactionMode::Handoff));
    assert!(handoff.get("anthropic_beta").is_none() && handoff.get("compaction").is_none());
    let block = Block::Compaction { content: "so far".into(), signature: "s".into() };
    let checkpoint = Message { role: Role::Assistant, content: vec![block] };
    let with = |compaction_blocks| {
        body(&ModelRequest { messages: vec![checkpoint.clone()], compaction_blocks, ..request(OPUS) })
    };
    assert_eq!(with(true)["anthropic_beta"], json!([COMPACTION_BETA]));
    assert!(with(false).get("anthropic_beta").is_none());
}
