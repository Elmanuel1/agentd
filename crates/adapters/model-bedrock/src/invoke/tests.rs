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

#[test]
fn e132_past_tool_calls_go_as_anthropic_blocks_when_no_tool_is_offered() {
    let call = Block::ToolUse { id: "t".into(), name: "read".into(), input: json!({"path": "/a"}) };
    let result = Block::ToolResult { tool_use_id: "t".into(), content: "x".into(), is_error: false };
    let messages = vec![
        Message { role: Role::User, content: vec![Block::text("go")] },
        Message { role: Role::Assistant, content: vec![call] },
        Message { role: Role::User, content: vec![result] },
    ];
    let b = body(&ModelRequest { messages, ..request("us.anthropic.claude-haiku-4-5-20251001-v1:0") });
    assert!(b.get("tools").is_none());
    assert_eq!(b["messages"][1]["content"][0]["type"], "tool_use");
    assert_eq!(b["messages"][2]["content"][0]["type"], "tool_result");
}

#[test]
fn e56_a_reply_with_no_content_is_an_empty_turn() {
    let usage = json!({"input_tokens": 3, "output_tokens": 1});
    let reply = anthropic::parse(&json!({"content": [], "stop_reason": "end_turn", "usage": usage})).unwrap();
    assert_eq!((reply.content, reply.stop), (Vec::new(), engine::model::StopKind::EndTurn));
}

#[test]
fn br_68_a_summary_sent_as_text_counts_as_text() {
    let block = Block::Compaction { content: "so far".into(), signature: "s".into() };
    let messages = vec![
        Message { role: Role::Assistant, content: vec![block] },
        Message { role: Role::User, content: vec![Block::text("go on")] },
    ];
    let sent = |compaction_blocks| {
        let req = ModelRequest { messages: messages.clone(), compaction_blocks, ..request(OPUS) };
        Kinds::sent_in(&body(&req)).to_string()
    };
    assert_eq!((sent(true).as_str(), sent(false).as_str()), ("compaction=1 text=1", "text=2"));
}
