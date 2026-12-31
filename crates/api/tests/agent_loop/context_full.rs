//! A reply that fills the model's context window: the thread compacts and
//! the turn goes on (D31), or fails when a compaction does not help.

use std::sync::LazyLock;
use std::time::Duration;

use axum::http::StatusCode;
use opentelemetry::KeyValue;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use serde_json::{Value, json};
use test_support::LogLines;

use super::common::{self, Auth, KEY, Rig, request, send_to};
use super::cutoff::{coordinate, heard};
use super::{
    Block, CompactionMode, Say, Scripted, Tune, events_until, message, on_loop, send, session, worker,
};
use engine::turn::history::CONTINUE;

/// The process's metrics, set before the loop's instruments bind to them.
pub(super) static METRICS: LazyLock<(SdkMeterProvider, InMemoryMetricExporter)> = LazyLock::new(|| {
    let out = InMemoryMetricExporter::default();
    let meters =
        SdkMeterProvider::builder().with_reader(PeriodicReader::builder(out.clone()).build()).build();
    opentelemetry::global::set_meter_provider(meters.clone());
    (meters, out)
});

/// The compactions counted so far that left a checkpoint, by `mode`, because a reply filled the window.
fn compactions(mode: &'static str) -> u64 {
    let (meters, out) = &*METRICS;
    meters.force_flush().unwrap();
    let exported = out.get_finished_metrics().unwrap();
    let labels = [("outcome", "compacted"), ("mode", mode), ("reason", "context_full")];
    let labels = labels.map(|(key, value)| KeyValue::new(key, value));
    let metrics = exported.last().into_iter().flat_map(|r| r.scope_metrics()).flat_map(|s| s.metrics());
    let points = metrics.filter(|m| m.name() == "agentd.loop.compactions").map(|m| match m.data() {
        AggregatedMetrics::U64(MetricData::Sum(sum)) => sum
            .data_points()
            .filter(|p| labels.iter().all(|l| p.attributes().any(|a| a == l)))
            .map(|p| p.value())
            .sum::<u64>(),
        other => panic!("{other:?}"),
    });
    points.sum()
}

/// `session`'s one line that holds `message`.
fn logged(lines: &LogLines, message: &str, session: &str) -> Value {
    let mut found = lines.holding(message);
    found.retain(|line| line["session"] == session);
    assert_eq!(found.len(), 1, "{message}: {found:?}");
    let line = found.remove(0);
    assert!(line["thread"].as_str().is_some_and(|t| !t.is_empty()), "{line}");
    assert_eq!(line["model"], "claude-haiku-5-5");
    line
}

#[tokio::test]
async fn e60_e61_a_reply_that_fills_the_window_is_kept_and_continued_after_a_compaction() {
    let Some(rig) = Rig::new().await else { return };
    let script = vec![Say::Text("one"), Say::Text("two"), Say::Full("part one, "), Say::Text("part two")];
    let model = Scripted::new(script);
    let (lines, _guard) = LogLines::capture();
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let before = compactions("provider");
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    for (i, text) in ["first", "second", "third"].into_iter().enumerate() {
        send(&app, &s, message(text)).await;
        events_until(&app, &s, "session.status_idle", i + 1).await;
    }
    let events = events_until(&app, &s, "session.status_idle", 3).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    assert!(!events.iter().any(|e| e["type"] == "agent.tool_use"), "E60: the call it cut off did not run");
    let full = logged(&lines, "a reply filled the context window", &s);
    assert_eq!([&full["level"], &full["api"]], ["INFO", "messages"], "BR-66");
    let compacted = logged(&lines, "the thread compacted", &s);
    let fields = ["level", "anthropic_name", "supports_anthropic_compaction", "mode", "reason"];
    let said = ["INFO", "claude-haiku-5-5", "true", "provider", "context_full"];
    assert_eq!(fields.map(|f| compacted[f].as_str().unwrap_or_default()), said, "BR-65");
    assert_eq!(compactions("provider") - before, 1, "BR-73");
    let asked = model.asked.lock();
    assert_eq!((asked.len(), asked.iter().filter(|r| r.compact.is_some()).count()), (5, 1));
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
    let (lines, _guard) = LogLines::capture();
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
    let mut refilled = lines.holding("the turn ended on a model error");
    refilled.retain(|line| line["session"] == s.as_str());
    assert_eq!(refilled.len(), 1, "{refilled:?}");
    assert_eq!([&refilled[0]["level"], &refilled[0]["code"]], ["WARN", "context_full"], "BR-78");
    let why = refilled[0]["error"].as_str().unwrap();
    assert!(why.contains("still exceeded after a compaction") && why.contains("claude-haiku-5-5"), "{why}");
    assert!(refilled[0]["thread"].as_str().is_some_and(|t| !t.is_empty()));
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
    let before = compactions("handoff");
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    for (i, text) in ["first", "second", "third"].into_iter().enumerate() {
        send(&app, &s, message(text)).await;
        events_until(&app, &s, "session.status_idle", i + 1).await;
    }
    assert_eq!(compactions("handoff") - before, 1, "BR-73");
    let asked = model.asked.lock();
    let modes: Vec<_> = asked.iter().filter_map(|r| r.compact.as_ref().map(|c| c.mode)).collect();
    assert_eq!(modes, [CompactionMode::Provider, CompactionMode::Handoff]);
    let next = asked.last().unwrap();
    let summary = "A summary of the conversation so far:\n\nthe summary";
    assert_eq!(next.messages[0].content, [Block::text(summary)], "its text is the checkpoint");
}

#[tokio::test]
async fn a_compaction_refused_after_an_interrupt_is_not_run_again() {
    refused_after_an_interrupt(false).await;
}

#[tokio::test]
async fn a_compaction_refused_after_its_session_is_deleted_is_not_run_again() {
    refused_after_an_interrupt(true).await;
}

/// The provider refuses a compaction once the client interrupted the session and, when `deleted`, deleted it.
async fn refused_after_an_interrupt(deleted: bool) {
    let Some(rig) = Rig::new().await else { return };
    let script = vec![Say::Text("one"), Say::Text("two"), Say::Full("a")];
    let model = std::sync::Arc::new(Scripted {
        refuses_compaction: true,
        refusal: Some(tokio::sync::Notify::new()),
        ..std::sync::Arc::into_inner(Scripted::new(script)).unwrap()
    });
    let (lines, _guard) = LogLines::capture();
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    for (i, text) in ["first", "second"].into_iter().enumerate() {
        send(&app, &s, message(text)).await;
        events_until(&app, &s, "session.status_idle", i + 1).await;
    }
    send(&app, &s, message("third")).await;
    events_until(&app, &s, "span.model_request_start", 4).await;
    send(&app, &s, json!({"events": [{"type": "user.interrupt"}]})).await;
    // The session's own step takes the interrupt while the provider still works.
    events_until(&app, &s, "session.status_idle", 3).await;
    if deleted {
        let (st, _) =
            send_to(&app, request("DELETE", &format!("/v1/sessions/{s}"), Auth::Key(KEY), None)).await;
        assert_eq!(st, StatusCode::OK);
    }
    model.refusal.as_ref().unwrap().notify_one();
    if deleted {
        // Its log is gone, so the step's own line says that it ended.
        let ended = || {
            let of = |line: &str| lines.holding(line).iter().any(|l| l["session"] == s);
            of("loop: the step failed") || of("loop: the step's claim is gone")
        };
        let wait = async {
            while !ended() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(Duration::from_secs(5), wait).await.expect("the step ends");
    } else {
        let events = events_until(&app, &s, "span.model_request_end", 4).await;
        let idle = events.iter().rfind(|e| e["type"] == "session.status_idle").unwrap();
        assert_eq!(idle["stop_reason"], json!({"type": "end_turn"}));
    }
    let asked = model.asked.lock();
    let modes: Vec<_> = asked.iter().filter_map(|r| r.compact.as_ref().map(|c| c.mode)).collect();
    assert_eq!(modes, [CompactionMode::Provider], "no handoff follows the interrupt");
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
async fn br_93_a_compaction_that_covers_a_continued_reply_keeps_it_in_the_turn_s_count() {
    let Some(rig) = Rig::new().await else { return };
    let call = || Say::Tool("unknown", json!({}));
    let model = Scripted::new(vec![Say::Cut("the first part", None), call(), call(), call(), Say::Full("b")]);
    *model.window.lock() = 2_000;
    *model.input.lock() = 1_700;
    let (app, _worker) = worker(&rig, model.clone(), Tune { continuations: 1, ..Tune::default() }).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hello")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "retries_exhausted"}));
    let asked = model.asked.lock();
    assert_eq!(asked.iter().filter(|r| r.compact.is_none()).count(), 5, "no call follows the full window");
    let last = asked.last().unwrap();
    let sent = serde_json::to_string(&last.messages).unwrap();
    assert!(last.compact.is_none() && !sent.contains("the first part"), "a checkpoint covers it: {sent}");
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
