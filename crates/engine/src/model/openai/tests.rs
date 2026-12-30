use super::*;
use crate::model::{Compact, CompactionMode};

#[test]
fn tool_results_become_tool_messages_and_text_follows_them() {
    let req = ModelRequest {
        model: "openai/gpt-6-luna".into(),
        agent: "a".into(),
        end_user: "u".into(),
        system: "sys".into(),
        messages: vec![
            Message {
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "c1".into(),
                    name: "bash".into(),
                    input: json!({"command": "ls"}),
                }],
            },
            Message {
                role: Role::User,
                content: vec![
                    Block::ToolResult { tool_use_id: "c1".into(), content: "boom".into(), is_error: true },
                    Block::text("and also"),
                ],
            },
        ],
        tools: vec![],
        max_tokens: 10,
        effort: Some("max".into()),
        ..ModelRequest::default()
    };
    let b = body(&req);
    let m = b["messages"].as_array().unwrap();
    assert_eq!(m[0]["role"], "system");
    assert_eq!(m[1]["tool_calls"][0]["function"]["arguments"], "{\"command\":\"ls\"}");
    assert_eq!(m[2]["role"], "tool");
    assert_eq!(m[2]["content"], "Error: boom");
    assert_eq!(m[3]["role"], "user");
    assert_eq!(b["reasoning"]["effort"], "high");
    assert_eq!(b["user"], "u");
}

#[test]
fn a_response_maps_calls_and_cached_usage() {
    let r = parse(&json!({
        "choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [
            {"id": "c", "type": "function", "function": {"name": "read", "arguments": "{\"file_path\":\"/x\"}"}}]}}],
        "usage": {"prompt_tokens": 100, "completion_tokens": 7, "prompt_tokens_details": {"cached_tokens": 60},
                  "completion_tokens_details": {"reasoning_tokens": 3}},
    }))
    .unwrap();
    assert_eq!(r.stop, StopKind::ToolUse);
    assert_eq!(r.usage.input_tokens, 40);
    assert_eq!(r.usage.cache_read_input_tokens, 60);
    assert!(r.thought);
    assert_eq!(r.reasoning, None, "reasoning tokens alone carry no text");
    assert_eq!(r.tool_uses().next().unwrap().2["file_path"], "/x");
}

#[test]
fn a_response_keeps_its_readable_reasoning() {
    let reply = |msg: serde_json::Value| {
        parse(&json!({"choices": [{"finish_reason": "stop", "message": msg}]})).unwrap()
    };
    let r = reply(json!({"content": "hi", "reasoning": " Check page 3. "}));
    assert_eq!(r.reasoning.as_deref(), Some("Check page 3."));
    assert!(r.thought);
    assert_eq!(r.content, vec![Block::text("hi")], "the reasoning is not part of what is sent back");
    let r = reply(json!({"content": "hi", "reasoning": null, "reasoning_details": [
        {"type": "reasoning.summary", "summary": "Read the addendum."},
        {"type": "reasoning.encrypted", "data": "enc"},
        {"type": "reasoning.text", "text": "Then cite it."}]}));
    assert_eq!(r.reasoning.as_deref(), Some("Read the addendum.\n\nThen cite it."));
    let r = reply(
        json!({"content": "hi", "reasoning_details": [{"type": "reasoning.encrypted", "data": "enc"}]}),
    );
    assert_eq!(r.reasoning, None);
    assert!(!r.thought);
}

#[test]
fn a_response_cut_off_mid_call_stopped_at_the_output_cap() {
    let r = parse(&json!({
        "choices": [{"finish_reason": "length", "message": {"content": null, "tool_calls": [
            {"id": "c", "type": "function", "function": {"name": "read", "arguments": "{\"file_path\":\"/x\"}"}}]}}],
    }))
    .unwrap();
    assert_eq!(r.stop, StopKind::MaxTokens, "not ToolUse: the call may be incomplete");
}

#[test]
fn e130_a_checkpoint_from_another_provider_goes_as_the_user_s_text() {
    let block = Block::Compaction { content: "so far".into(), signature: "sig".into() };
    let req = ModelRequest {
        messages: vec![Message { role: Role::Assistant, content: vec![block] }],
        ..ModelRequest::default()
    };
    assert_eq!(body(&req)["messages"][1], json!({"role": "user", "content": "so far"}));
}

#[test]
fn naming_scenarios() {
    // The whole loop's own test gives each kind of call its name.
    let rows: Vec<_> = test_support::user_profile_scenarios("naming")
        .into_iter()
        .filter(|r| r["provider"] == "openai-compatible")
        .collect();
    assert_eq!(rows.len(), 24);
    for row in rows {
        let compact = (row["call"] == "compaction")
            .then(|| Compact { mode: CompactionMode::Handoff, instructions: "sum up".into() });
        let request = ModelRequest { end_user: "uprof_1".into(), compact, ..ModelRequest::default() };
        assert_eq!(body(&request)["user"], "uprof_1", "{}", row["ID"]);
    }
}
