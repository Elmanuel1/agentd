use aws_sdk_bedrockruntime::operation::converse::ConverseOutput as Reply;
use aws_sdk_bedrockruntime::types::{
    ContentBlock, ConversationRole, ConverseOutput, Message as SdkMessage, ReasoningContentBlock,
    ReasoningTextBlock, StopReason, TokenUsage, ToolResultContentBlock, ToolResultStatus,
};
use engine::model::{Block, Compact, CompactionMode, ErrorClass, Message, PreviousCall, Role, StopKind};
use serde_json::json;

use super::*;

const NOVA: &str = "us.amazon.nova-pro-v1:0";
const LLAMA: &str = "us.meta.llama4-maverick-17b-instruct-v1:0";
const ERGO: &str = "global.amazon.ergo-1.0";

fn user(content: Vec<Block>) -> Message {
    Message { role: Role::User, content }
}

fn assistant(content: Vec<Block>) -> Message {
    Message { role: Role::Assistant, content }
}

fn call(id: &str) -> Block {
    Block::ToolUse { id: id.into(), name: "read".into(), input: json!({"path": "/a"}) }
}

fn result(id: &str, content: &str, is_error: bool) -> Block {
    Block::ToolResult { tool_use_id: id.into(), content: content.into(), is_error }
}

fn tool(description: &str) -> ModelTool {
    ModelTool {
        name: "read".into(),
        description: description.into(),
        input_schema: json!({"type": "object"}),
    }
}

fn request(model: &str, messages: Vec<Message>) -> ModelRequest {
    ModelRequest {
        model: model.into(),
        system: "be brief".into(),
        messages,
        tools: vec![tool("reads")],
        ..ModelRequest::default()
    }
}

fn sent(req: &ModelRequest) -> Vec<SdkMessage> {
    messages::messages(req, &CachePoints::of(req)).unwrap().messages
}

/// Each message as its role and its blocks' kinds or text.
fn outline(messages: &[SdkMessage]) -> Vec<String> {
    let block = |b: &ContentBlock| match b {
        ContentBlock::Text(text) => text.clone(),
        ContentBlock::ToolUse(call) => format!("<use {}>", call.tool_use_id()),
        ContentBlock::ToolResult(result) => format!("<result {}>", result.tool_use_id()),
        ContentBlock::CachePoint(_) => "<cache>".into(),
        other => panic!("{other:?}"),
    };
    let line = |m: &SdkMessage| {
        let blocks: Vec<String> = m.content().iter().map(block).collect();
        format!("{}: {}", m.role().as_str(), blocks.join(" | "))
    };
    messages.iter().map(line).collect()
}

fn failed_result(model: &str) -> (Option<ToolResultStatus>, String) {
    let thread = vec![
        user(vec![Block::text("go")]),
        assistant(vec![call("t")]),
        user(vec![result("t", "boom", true)]),
    ];
    let messages = sent(&request(model, thread));
    let ContentBlock::ToolResult(result) = &messages[2].content()[0] else { panic!() };
    let ToolResultContentBlock::Text(text) = &result.content()[0] else { panic!() };
    (result.status().cloned(), text.clone())
}

#[test]
fn e78_e79_e80_only_nova_takes_a_failed_result_s_status() {
    for nova in ["amazon.nova-pro-v1:0", NOVA] {
        assert_eq!(failed_result(nova), (Some(ToolResultStatus::Error), "boom".into()));
    }
    assert_eq!(failed_result(LLAMA), (None, "Error: boom".into()));
}

#[test]
fn e139_e140_blank_and_thinking_only_messages_go_and_same_roles_merge() {
    let thinking = Block::Thinking { thinking: "hm".into(), signature: "s".into() };
    for blank in [Block::text("  "), thinking] {
        let thread = vec![user(vec![Block::text("a")]), assistant(vec![blank]), user(vec![Block::text("b")])];
        assert_eq!(outline(&sent(&request(LLAMA, thread))), ["user: a | b"]);
    }
    let empty =
        vec![user(vec![Block::text("a")]), assistant(vec![call("t")]), user(vec![result("t", "", false)])];
    let messages = sent(&request(LLAMA, empty));
    let ContentBlock::ToolResult(result) = &messages[2].content()[0] else { panic!() };
    assert_eq!(result.content(), [ToolResultContentBlock::Text("(no output)".into())]);
}

#[test]
fn e32_e65_a_provider_checkpoint_is_the_user_s_text() {
    let block = Block::Compaction { content: "so far".into(), signature: "s".into() };
    let thread = vec![assistant(vec![block]), user(vec![Block::text("go on")])];
    assert_eq!(outline(&sent(&request(NOVA, thread))), ["user: so far | go on"]);
}

#[test]
fn e34_tool_blocks_are_text_when_no_tool_is_offered() {
    let thread =
        vec![user(vec![Block::text("go")]), assistant(vec![call("t")]), user(vec![result("t", "x", true)])];
    let req = ModelRequest { tools: Vec::new(), ..request(LLAMA, thread) };
    assert_eq!(
        outline(&sent(&req)),
        [
            "user: go",
            "assistant: Called the tool `read` with {\"path\":\"/a\"}",
            "user: The tool returned: Error: x"
        ]
    );
    assert!(tools(&req.tools, &CachePoints::of(&req)).unwrap().is_none());
}

#[test]
fn br_68_blocks_are_counted_as_they_are_sent() {
    let thinking = Block::Thinking { thinking: "hm".into(), signature: "s".into() };
    let thread = vec![assistant(vec![thinking, call("t")]), user(vec![result("t", "x", false)])];
    let counts = |tools| {
        let req = ModelRequest { tools, ..request(NOVA, thread.clone()) };
        let messages = messages::messages(&req, &CachePoints::of(&req)).unwrap();
        (messages.sent.to_string(), messages.left_out.to_string())
    };
    // The omitted-messages text opens a thread that starts with a reply.
    assert_eq!(counts(vec![tool("reads")]), ("text=1 tool_result=1 tool_use=1".into(), "thinking=1".into()));
    assert_eq!(counts(Vec::new()), ("text=3".into(), "thinking=1".into()));
}

#[test]
fn e31_e126_a_handoff_joins_the_user_s_last_message_and_a_cut_thread_still_starts_with_the_user() {
    let thread = vec![assistant(vec![call("t")]), user(vec![result("t", "x", false)])];
    let compact = Some(Compact { mode: CompactionMode::Handoff, instructions: "hand off".into() });
    let req = ModelRequest { compact, ..request(LLAMA, thread) };
    assert_eq!(
        outline(&sent(&req)),
        ["user: (earlier messages omitted)", "assistant: <use t>", "user: <result t> | hand off"]
    );
}

#[test]
fn e33_e88_an_empty_system_prompt_sends_no_system() {
    let req = ModelRequest { system: String::new(), tools: Vec::new(), ..request(ERGO, Vec::new()) };
    assert!(system(&req, &CachePoints::of(&req)).unwrap().is_empty());
}

#[test]
fn e122_an_empty_tool_description_is_left_out() {
    let config = tools(&[tool("")], &CachePoints::default()).unwrap().unwrap();
    let Tool::ToolSpec(spec) = &config.tools()[0] else { panic!() };
    assert_eq!((spec.name(), spec.description()), ("read", None));
}

/// A thread of two answered calls and a third request.
fn two_calls() -> Vec<Message> {
    vec![
        user(vec![Block::text("1")]),
        assistant(vec![call("t")]),
        user(vec![result("t", "x", false)]),
        assistant(vec![Block::text("2")]),
        user(vec![Block::text("3")]),
    ]
}

fn after(model: &str, previous: Option<(u64, usize)>) -> ModelRequest {
    let previous = previous.map(|(prompt_tokens, turns)| PreviousCall { prompt_tokens, turns });
    ModelRequest { previous, ..request(model, two_calls()) }
}

#[test]
fn e81_e82_e86_e89_nova_caches_the_system_prompt_and_what_its_last_calls_sent() {
    let both = after(NOVA, Some((12_000, 2)));
    let expected =
        ["user: 1 | <cache>", "assistant: <use t>", "user: <result t> | <cache>", "assistant: 2", "user: 3"];
    assert_eq!(outline(&sent(&both)), expected);
    let points = CachePoints::of(&both);
    let blocks = system(&both, &points).unwrap();
    let SystemContentBlock::CachePoint(point) = &blocks[1] else { panic!() };
    assert_eq!(point.ttl(), None);
    assert_eq!(tools(&both.tools, &points).unwrap().unwrap().tools().len(), 1, "no tool carries one");
    assert_eq!(CachePoints::of(&after(NOVA, Some((9_000, 1)))).messages, [2]);
    let micro = CachePoints::of(&after("amazon.nova-micro-v1:0", Some((600, 1))));
    assert!(micro.system, "E89: sent below the model's minimum too");
    let compacted = CachePoints::of(&after(NOVA, Some((15_000, 0))));
    assert_eq!((compacted.system, compacted.messages.len()), (true, 0));
}

#[test]
fn e83_e84_e90_a_long_or_uncounted_prefix_and_other_vendors_get_no_cache_point() {
    assert!(CachePoints::of(&after(NOVA, Some((19_999, 2)))).system);
    for none in [
        after(NOVA, None),
        after(NOVA, Some((20_000, 2))),
        after(LLAMA, Some((5_000, 2))),
        after("deepseek.v3.2", Some((5_000, 2))),
    ] {
        assert_eq!(CachePoints::of(&none), CachePoints::default(), "{}", none.model);
    }
}

#[test]
fn e87_ergo_caches_its_system_prompt_and_its_tools() {
    let req = after(ERGO, None);
    let points = CachePoints::of(&req);
    assert_eq!(system(&req, &points).unwrap().len(), 2);
    let config = tools(&req.tools, &points).unwrap().unwrap();
    assert!(matches!(config.tools(), [Tool::ToolSpec(_), Tool::CachePoint(_)]));
    assert!(!outline(&sent(&req)).join("").contains("<cache>"));
}

fn reply(stop: StopReason, content: Vec<ContentBlock>, usage: Option<TokenUsage>) -> Reply {
    let message = SdkMessage::builder().role(ConversationRole::Assistant).set_content(Some(content));
    let output = ConverseOutput::Message(message.build().unwrap());
    Reply::builder().output(output).stop_reason(stop).set_usage(usage).build().unwrap()
}

#[test]
fn e28_a_reply_s_text_calls_reasoning_and_usage_are_read() {
    let reasoning = ReasoningTextBlock::builder().text(" think ").build().unwrap();
    let call = aws_sdk_bedrockruntime::types::ToolUseBlock::builder()
        .tool_use_id("t")
        .name("read")
        .input(document::from_json(&json!({"path": "/a"})))
        .build()
        .unwrap();
    let content = vec![
        ContentBlock::ReasoningContent(ReasoningContentBlock::ReasoningText(reasoning)),
        ContentBlock::Text("hi".into()),
        ContentBlock::ToolUse(call),
    ];
    let usage = TokenUsage::builder().input_tokens(1).output_tokens(2).total_tokens(3);
    let usage = usage.cache_read_input_tokens(4).cache_write_input_tokens(5).build().unwrap();
    let r = reply::read(NOVA, &reply(StopReason::ToolUse, content, Some(usage))).unwrap();
    assert_eq!(r.content, [Block::text("hi"), self::call("t")]);
    assert_eq!((r.stop, r.reasoning.as_deref(), r.thought), (StopKind::ToolUse, Some("think"), true));
    let u = &r.usage;
    let counts = [u.input_tokens, u.output_tokens, u.cache_read_input_tokens, u.cache_creation_input_tokens];
    assert_eq!(counts, [1, 2, 4, 5]);
}

#[test]
fn e29_e30_e53_each_stop_reason_means_what_the_loop_does_next() {
    let stop =
        |reason: &str| reply::read(NOVA, &reply(StopReason::from(reason), Vec::new(), None)).map(|r| r.stop);
    for (reason, kind) in [
        ("end_turn", StopKind::EndTurn),
        ("tool_use", StopKind::ToolUse),
        ("max_tokens", StopKind::MaxTokens),
        ("model_context_window_exceeded", StopKind::ContextFull),
        ("stop_sequence", StopKind::EndTurn),
        ("guardrail_intervened", StopKind::EndTurn),
        ("content_filtered", StopKind::EndTurn),
        ("something_new", StopKind::EndTurn),
    ] {
        assert_eq!(stop(reason), Ok(kind), "{reason}");
    }
    for malformed in ["malformed_tool_use", "malformed_model_output"] {
        let error = stop(malformed).unwrap_err();
        assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Retryable, "malformed_output"));
        assert!(error.message.contains(malformed));
    }
}

#[test]
fn br_86_a_usage_count_the_reply_leaves_out_is_zero() {
    let counts = |usage| {
        let u = reply::read(NOVA, &reply(StopReason::EndTurn, Vec::new(), usage)).unwrap().usage;
        [u.input_tokens, u.output_tokens, u.cache_read_input_tokens, u.cache_creation_input_tokens]
    };
    assert_eq!(counts(None), [0; 4]);
    let uncached = TokenUsage::builder().input_tokens(1).output_tokens(2).total_tokens(3).build().unwrap();
    assert_eq!(counts(Some(uncached)), [1, 2, 0, 0]);
}

#[test]
fn e54_an_output_the_sdk_does_not_know_fails_naming_the_model() {
    let reply = Reply::builder().stop_reason(StopReason::EndTurn).build().unwrap();
    let error = reply::read(NOVA, &reply).unwrap_err();
    assert_eq!(error.class, ErrorClass::Fatal);
    assert!(error.message.contains(NOVA));
}
