//! A client that stops the agent and then writes again gets an answer.

use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use engine::model::Block;
use serde_json::{Value, json};
use sessions::events::{
    AgentEvent, Event, EventPayload, SessionEvent, SpanEvent, SpanModelUsage, StopReason, UserEvent,
};
use sessions::store::Wake;
use sessions::types::{SessionId, ThreadId, primary_thread_id};
use shared::{ContentBlock, Timestamp};

use super::common::Rig;
use super::mcp::{calls_reach, mcp_session, serve};
use super::{Say, Scripted, Tune, db, events_until, message, on_loop, send, session, toolset, types, worker};

const INTERRUPTED: &str = "Tool execution was interrupted before completion. Please retry.";

fn interrupt() -> Value {
    json!({"events": [{"type": "user.interrupt"}]})
}

/// Send `text` as the session's `n`th turn to end, and check the model answered it with `answer`.
async fn answered(app: &Router, s: &str, text: &str, n: usize, answer: &str) -> Vec<Value> {
    let (st, body) = send(app, s, message(text)).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(app, s, "session.status_idle", n).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let said = events.iter().rfind(|e| e["type"] == "agent.message").expect("an answer");
    assert_eq!(said["content"][0]["text"], answer);
    events
}

/// Stop a session that waits on one call, then write to it: the call gets
/// an error result of type `kind`, and the message an answer.
async fn stop_while_waiting(say: Say, tools: Value, kind: &str) {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![say, Say::Text("sure")]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("self_hosted").await;
    let s = session(&app, &env, tools).await;
    send(&app, &s, message("clean up")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(events.last().unwrap()["stop_reason"]["type"], "requires_action");
    send(&app, &s, interrupt()).await;
    let events = events_until(&app, &s, "session.status_idle", 2).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let closed: Vec<&Value> = events.iter().filter(|e| e["type"] == kind).collect();
    assert_eq!(closed.len(), 1, "{:?}", types(&events));
    assert_eq!(
        (&closed[0]["is_error"], &closed[0]["content"][0]["text"]),
        (&json!(true), &json!(INTERRUPTED))
    );
    assert_eq!(model.asked.lock().len(), 1, "the interrupt calls no model");
    answered(&app, &s, "do something else", 3, "sure").await;
    let asked = model.asked.lock();
    let last = &asked.last().unwrap().messages.last().unwrap().content;
    assert!(
        matches!(&last[..], [Block::ToolResult { is_error: true, .. }, Block::Text { text }] if text == "do something else"),
        "{last:?}"
    );
}

#[tokio::test]
async fn a_message_after_a_stop_while_a_call_waits_for_approval_is_answered() {
    let bash = Say::Tool("bash", json!({"command": "rm x"}));
    stop_while_waiting(bash, toolset("always_ask"), "agent.tool_result").await;
}

#[tokio::test]
async fn a_message_after_a_stop_while_a_custom_call_waits_is_answered() {
    let tools = json!([{"type": "custom", "name": "lookup", "description": "Look a value up.", "input_schema": {"type": "object"}}]);
    stop_while_waiting(Say::Tool("lookup", json!({"k": 1})), tools, "user.custom_tool_result").await;
}

#[tokio::test]
async fn a_message_after_a_stop_while_the_model_works_is_answered() {
    let Some(rig) = Rig::new().await else { return };
    let (app, _worker) = on_loop(&rig, Scripted::new(vec![Say::Hold, Say::Text("sure")])).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("write a long story")).await;
    events_until(&app, &s, "span.model_request_start", 1).await;
    send(&app, &s, interrupt()).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    answered(&app, &s, "a short one", 2, "sure").await;
}

#[tokio::test]
async fn a_message_sent_with_the_interrupt_starts_the_next_turn() {
    // Live's documented redirect.
    let Some(rig) = Rig::new().await else { return };
    let (app, _worker) = on_loop(&rig, Scripted::new(vec![Say::Hold, Say::Text("sure")])).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("write a long story")).await;
    events_until(&app, &s, "span.model_request_start", 1).await;
    let mut redirect = interrupt();
    redirect["events"].as_array_mut().unwrap().push(message("a short one")["events"][0].clone());
    let (st, body) = send(&app, &s, redirect).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(&app, &s, "session.status_idle", 2).await;
    let t = types(&events);
    let at = |kind: &str| t.iter().position(|k| *k == kind).unwrap();
    assert!(at("user.interrupt") < at("session.status_idle"), "{t:?}");
    assert!(at("session.status_idle") < at("agent.message"), "the turn ends before the next: {t:?}");
}

#[tokio::test]
async fn a_stop_between_mcp_calls_sends_no_more_of_them_and_the_next_message_is_answered() {
    let Some(rig) = Rig::new().await else { return };
    let (server, url, guard) = serve().await;
    let calls = vec![("mcp__docs__hang", json!({"q": "1"})), ("mcp__docs__lookup", json!({"q": "2"}))];
    let model = Scripted::new(vec![Say::Calls(calls), Say::Text("sure")]);
    let tune = Tune { guard, mcp_timeout: Some(Duration::from_secs(2)), ..Tune::default() };
    let (app, _worker) = worker(&rig, model.clone(), tune).await;
    let env = rig.environment("cloud").await;
    let s = mcp_session(&app, &env, &url, Some("always_allow"), json!([])).await;
    send(&app, &s, message("look both up")).await;
    calls_reach(&server, 1).await;
    send(&app, &s, interrupt()).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    // Sent while the first call still runs.
    answered(&app, &s, "never mind", 2, "sure").await;
    assert_eq!(server.count("tools/call"), 1, "the second call never goes out");
    assert_eq!(model.asked.lock().len(), 2);
}

/// Append `events` to the log as the loop would have written them.
async fn write(rig: &Rig, s: &str, events: &[Event]) {
    let id = SessionId::parse(s).unwrap();
    let log = &rig.stores.session_events;
    log.append_events(&rig.ctx().workspace, &id, events, Wake::No).await.unwrap();
}

fn done(payload: impl Into<EventPayload>) -> Event {
    Event { processed_at: Some(Timestamp::now()), ..Event::new(payload.into()) }
}

fn idle(thread: &ThreadId) -> [Event; 2] {
    let stop_reason = StopReason::EndTurn {};
    let agent_name = "a".into();
    let own = SessionEvent::ThreadStatusIdle { agent_name, stop_reason, stop_details: None };
    [
        Event { session_thread_id: Some(thread.clone()), ..done(own) },
        done(SessionEvent::StatusIdle { stop_reason: StopReason::EndTurn {} }),
    ]
}

#[tokio::test]
async fn a_session_stopped_with_its_call_left_open_answers_its_next_message() {
    // A log that holds an interrupt and no result for the call it stopped.
    let Some(rig) = Rig::new().await else { return };
    let ask = Say::Tool("bash", json!({"command": "rm x"}));
    let (app, _worker) = on_loop(&rig, Scripted::new(vec![ask, Say::Text("sure")])).await;
    let env = rig.environment("self_hosted").await;
    let s = session(&app, &env, toolset("always_ask")).await;
    send(&app, &s, message("clean up")).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    let thread = primary_thread_id(&SessionId::parse(&s).unwrap());
    let lost = done(UserEvent::Message { content: vec![ContentBlock::text("hello?")] });
    let log = [&[done(UserEvent::Interrupt {})][..], &idle(&thread), &[lost]].concat();
    write(&rig, &s, &log).await;
    answered(&app, &s, "anyone?", 3, "sure").await;
}

#[tokio::test]
async fn a_session_whose_call_missed_the_interrupt_answers_its_next_message() {
    // A log that holds a call the loop started after the interrupt, without
    // having read it.
    let Some(rig) = Rig::new().await else { return };
    let (app, _worker) = on_loop(&rig, Scripted::new(vec![Say::Text("one"), Say::Text("sure")])).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("go")).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    let start = done(SpanEvent::ModelRequestStart {});
    let end = done(SpanEvent::ModelRequestEnd {
        model_request_start_id: start.id.clone(),
        is_error: false,
        model_usage: SpanModelUsage::default(),
    });
    let reply = done(AgentEvent::Message { content: vec![ContentBlock::text("two")] });
    let lost = done(UserEvent::Message { content: vec![ContentBlock::text("hello?")] });
    let thread = primary_thread_id(&SessionId::parse(&s).unwrap());
    let call = [done(UserEvent::Interrupt {}), start.clone(), reply, end];
    write(&rig, &s, &[&call[..], &idle(&thread), &[lost]].concat()).await;
    let pg = db().await;
    let mut conn = pg.diesel.get().await.unwrap();
    let took = diesel::sql_query(
        "UPDATE session_events SET doc = jsonb_set(doc, '{engine}', '{\"took\": [], \"model\": \"m\"}'::jsonb) \
         WHERE session_id = $1 AND event_id = $2",
    )
    .bind::<diesel::sql_types::Text, _>(&s)
    .bind::<diesel::sql_types::Text, _>(start.id.as_str());
    assert_eq!(diesel_async::RunQueryDsl::execute(took, &mut *conn).await.unwrap(), 1);
    answered(&app, &s, "anyone?", 3, "sure").await;
}
