use super::*;
use crate::model::{Compact, CompactionMode};

#[test]
fn a_compaction_asks_with_its_instructions_and_its_block_goes_back_as_it_came() {
    // C1: the request's `compaction`, the reply's block and its iterations' usage.
    let block = Block::Compaction { content: "so far".into(), signature: "sig".into() };
    let req = ModelRequest {
        model: "claude-haiku-4-5".into(),
        agent: "a".into(),
        system: String::new(),
        messages: vec![
            Message { role: Role::Assistant, content: vec![block.clone()] },
            Message { role: Role::User, content: vec![Block::text("go on")] },
        ],
        tools: Vec::new(),
        max_tokens: 4096,
        compact: Some(Compact { mode: CompactionMode::Provider, instructions: "keep the goal".into() }),
        compaction_blocks: true,
        ..ModelRequest::default()
    };
    assert!(compacts(&req));
    let b = body(&req);
    assert_eq!(b["compaction"], json!({"type": "summarize", "instructions": "keep the goal"}));
    assert_eq!(
        b["messages"][0]["content"][0],
        json!({"type": "compaction", "content": "so far", "signature": "sig"})
    );
    let plain = ModelRequest { messages: vec![req.messages[1].clone()], compact: None, ..req };
    assert!(!compacts(&plain), "a request with no block sends no beta");
    let reply = parse(&json!({
        "content": [{"type": "compaction", "content": "new summary", "signature": "s2"}],
        "stop_reason": "compaction",
        "usage": {"input_tokens": 0, "output_tokens": 0,
                  "iterations": [{"type": "compaction", "input_tokens": 144, "output_tokens": 276}]},
    }))
    .unwrap();
    assert_eq!(reply.stop, StopKind::Compaction);
    assert_eq!(reply.content, [Block::Compaction { content: "new summary".into(), signature: "s2".into() }]);
    assert_eq!((reply.usage.input_tokens, reply.usage.output_tokens), (144, 276));
}

fn over_a_checkpoint(compact: Option<CompactionMode>, compaction_blocks: bool) -> ModelRequest {
    let block = Block::Compaction { content: "so far".into(), signature: "sig".into() };
    ModelRequest {
        model: "claude-haiku-4-5".into(),
        messages: vec![
            Message { role: Role::Assistant, content: vec![block] },
            Message { role: Role::User, content: vec![Block::text("go on")] },
        ],
        max_tokens: 4096,
        compact: compact.map(|mode| Compact { mode, instructions: "hand off".into() }),
        compaction_blocks,
        ..ModelRequest::default()
    }
}

#[test]
fn e48_e138_a_model_that_hands_off_reads_a_checkpoint_as_the_user_s_text_with_no_beta() {
    for compact in [None, Some(CompactionMode::Handoff)] {
        let req = over_a_checkpoint(compact, false);
        assert!(!compacts(&req));
        let b = body(&req);
        assert!(b.get("compaction").is_none());
        assert_eq!(
            b["messages"][0],
            json!({"role": "user", "content": [{"type": "text", "text": "so far"}]})
        );
    }
}

#[test]
fn a_handoff_is_the_last_user_message_after_the_cached_conversation() {
    let b = body(&over_a_checkpoint(Some(CompactionMode::Handoff), false));
    let messages = b["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 3);
    assert_eq!(messages[1]["content"][0]["cache_control"]["type"], "ephemeral");
    assert_eq!(messages[2], json!({"role": "user", "content": [{"type": "text", "text": "hand off"}]}));
}
