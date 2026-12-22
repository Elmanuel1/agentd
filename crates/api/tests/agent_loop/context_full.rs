//! A reply that fills the model's context window: the thread compacts and
//! the turn goes on (D31), or fails when a compaction does not help.

use serde_json::json;

use super::common::Rig;
use super::{Block, CompactionMode, Say, Scripted, events_until, message, on_loop, send, session};
use engine::turn::history::CONTINUE;

#[tokio::test]
async fn e60_a_reply_that_fills_the_window_is_kept_and_continued_after_a_compaction() {
    let Some(rig) = Rig::new().await else { return };
    let script = vec![Say::Text("one"), Say::Text("two"), Say::Full("part one, "), Say::Text("part two")];
    let model = Scripted::new(script);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    for (i, text) in ["first", "second", "third"].into_iter().enumerate() {
        send(&app, &s, message(text)).await;
        events_until(&app, &s, "session.status_idle", i + 1).await;
    }
    let events = events_until(&app, &s, "session.status_idle", 3).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    assert!(!events.iter().any(|e| e["type"] == "agent.tool_use"), "E60: the call it cut off did not run");
    let asked = model.asked.lock();
    let compactions = asked.iter().filter(|r| r.compact.is_some()).count();
    assert_eq!((asked.len(), compactions), (5, 1));
    assert!(asked[3].compact.is_some(), "the compaction comes before the next call");
    assert_eq!(asked[4].messages.last().unwrap().content, [Block::text(CONTINUE)]);
}

#[tokio::test]
async fn e36_a_window_filled_again_after_the_compaction_ends_the_turn() {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("one"), Say::Text("two"), Say::Full("a"), Say::Full("b")]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    for (i, text) in ["first", "second", "third"].into_iter().enumerate() {
        send(&app, &s, message(text)).await;
        events_until(&app, &s, "session.status_idle", i + 1).await;
    }
    let events = events_until(&app, &s, "session.status_idle", 3).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "retries_exhausted"}));
    let error = events.iter().find(|e| e["type"] == "session.error").unwrap();
    let said = error["error"]["message"].as_str().unwrap();
    assert!(said.contains("claude-haiku-5-5") && said.contains("context window"), "{said}");
    assert_eq!(model.asked.lock().len(), 5, "the failing step calls no model");
}

#[tokio::test]
async fn e98_e143_a_compaction_the_provider_refuses_runs_again_at_once_as_a_handoff() {
    let Some(rig) = Rig::new().await else { return };
    let script = vec![Say::Text("one"), Say::Text("two"), Say::Full("a"), Say::Text("b")];
    let model = std::sync::Arc::new(Scripted {
        refuses_compaction: true,
        ..std::sync::Arc::into_inner(Scripted::new(script)).unwrap()
    });
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    for (i, text) in ["first", "second", "third"].into_iter().enumerate() {
        send(&app, &s, message(text)).await;
        events_until(&app, &s, "session.status_idle", i + 1).await;
    }
    let asked = model.asked.lock();
    let modes: Vec<_> = asked.iter().filter_map(|r| r.compact.as_ref().map(|c| c.mode)).collect();
    assert_eq!(modes, [CompactionMode::Provider, CompactionMode::Handoff]);
    let next = asked.last().unwrap();
    let summary = "A summary of the conversation so far:\n\nthe summary";
    assert_eq!(next.messages[0].content, [Block::text(summary)], "its text is the checkpoint");
}
