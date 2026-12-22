//! A reply that fills the model's context window: the thread compacts and
//! the turn goes on (D31), or fails when a compaction does not help.

use serde_json::json;

use super::common::{self, Auth, KEY, Rig, request, send_to};
use super::cutoff::{coordinate, heard};
use super::{
    Block, CompactionMode, Say, Scripted, Tune, events_until, message, on_loop, send, session, worker,
};
use engine::turn::history::CONTINUE;

#[tokio::test]
async fn e60_e61_a_reply_that_fills_the_window_is_kept_and_continued_after_a_compaction() {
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
    let mut sent = asked.iter().flat_map(|r| &r.messages).flat_map(|m| &m.content);
    assert!(!sent.any(|b| matches!(b, Block::Thinking { .. })), "E61: unsigned thinking is not sent back");
}

#[tokio::test]
async fn e36_a_window_filled_again_after_the_compaction_ends_the_turn() {
    filled_twice(false).await;
}

#[tokio::test]
async fn e62_a_window_filled_again_after_a_refused_compaction_s_handoff_ends_the_turn() {
    filled_twice(true).await;
}

async fn filled_twice(refuses_compaction: bool) {
    let Some(rig) = Rig::new().await else { return };
    let script = vec![Say::Text("one"), Say::Text("two"), Say::Full("a"), Say::Full("b")];
    let model = std::sync::Arc::new(Scripted {
        refuses_compaction,
        ..std::sync::Arc::into_inner(Scripted::new(script)).unwrap()
    });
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
    let calls = if refuses_compaction { 6 } else { 5 };
    assert_eq!(model.asked.lock().len(), calls, "the failing step calls no model");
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

#[tokio::test]
async fn e142_a_full_window_at_the_last_continuation_stops_the_turn_with_no_compaction() {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Cut("a", None), Say::Full("b")]);
    let (app, _worker) = worker(&rig, model.clone(), Tune { continuations: 1, ..Tune::default() }).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hello")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "retries_exhausted"}));
    assert!(events.iter().any(|e| e["type"] == "session.error"));
    let asked = model.asked.lock();
    assert_eq!((asked.len(), asked.iter().filter(|r| r.compact.is_some()).count()), (2, 0));
}

#[tokio::test]
async fn e99_a_delegate_s_reply_that_filled_the_window_reaches_its_coordinator_whole() {
    let Some(rig) = Rig::new().await else { return };
    let name = format!("helper-{}", common::stamp());
    let coordinator = format!("coord-{}", common::stamp());
    let delegate = Say::Tool("create_agent", json!({"agent_name": name, "task": "extract"}));
    let model = Scripted::per_agent(vec![
        (coordinator.clone(), vec![delegate, Say::Text("waiting"), Say::Text("all done")]),
        (
            name.clone(),
            vec![
                Say::Cut("rows 1-20, ", None),
                Say::Cut("rows 21-40, ", None),
                Say::Full("rows 41-60, "),
                Say::Text("rows 61-80"),
            ],
        ),
    ]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let s = coordinate(&rig, &app, &coordinator, &name).await;
    send(&app, &s, message("run it")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let compacted = |r: &&engine::model::ModelRequest| r.agent == name && r.compact.is_some();
    assert_eq!(model.asked.lock().iter().filter(compacted).count(), 1);
    assert!(heard(&model, &coordinator, "rows 1-20, rows 21-40, rows 41-60, rows 61-80"));
}

#[tokio::test]
async fn e100_a_grade_that_filled_the_window_is_read_whole() {
    let Some(rig) = Rig::new().await else { return };
    let name = format!("writer-{}", common::stamp());
    let model = Scripted::per_agent(vec![
        (name.clone(), vec![Say::Text("a poem"), Say::Text("done")]),
        (
            "grader".to_owned(),
            vec![
                Say::Cut("{\"result\": ", None),
                Say::Cut("\"satisfied\", ", None),
                Say::Full("\"criteria\": "),
                Say::Text("[{\"criterion\": \"Poem\", \"met\": true, \"finding\": \"It is one.\"}]}"),
            ],
        ),
    ]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let agent = json!({"name": name, "model": "claude-haiku-5-5"});
    let (_, agent) = send_to(&app, request("POST", "/v1/agents", Auth::Key(KEY), Some(agent))).await;
    let body = json!({"agent": agent["id"], "environment_id": env});
    let (_, created) = send_to(&app, request("POST", "/v1/sessions", Auth::Key(KEY), Some(body))).await;
    let s = created["id"].as_str().unwrap().to_owned();
    let rubric = json!({"type": "text", "content": "### Poem\nA poem."});
    let outcome = json!({"type": "user.define_outcome", "description": "Write a poem.", "rubric": rubric, "max_iterations": 2});
    send(&app, &s, json!({"events": [outcome]})).await;
    let events = events_until(&app, &s, "span.outcome_evaluation_end", 1).await;
    let end = events.iter().find(|e| e["type"] == "span.outcome_evaluation_end").unwrap();
    assert_eq!(end["result"], "satisfied", "{end}");
    assert!(model.asked.lock().iter().any(|r| r.compact.is_some()), "the grader's thread compacted");
}
