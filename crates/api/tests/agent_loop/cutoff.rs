//! A response cut off at the output cap (`stop_reason: max_tokens`): the turn
//! goes on with a call that continues it, and stops on `retries_exhausted`
//! once it has continued as often as it may, never on `end_turn` as if it had
//! finished. Live's idle stop reasons are only `end_turn`, `requires_action`,
//! `budget_reached` and `retries_exhausted` (Managed Agents, "Respond when
//! the session goes idle").

use engine::model::{Block, Role, UNSTREAMED_MAX_TOKENS};
use engine::turn::history::CONTINUE;
use serde_json::{Value, json};

use super::common::{Auth, KEY, Rig, request, send_to};
use super::{
    ALLOW, Say, Scripted, Tune, events_until, message, on_loop, send, session, toolset, types, worker,
};

fn stops<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events.iter().filter(|e| e["type"] == kind).map(|e| &e["stop_reason"]["type"]).collect()
}

/// A session of an agent `coordinator` whose roster is one agent, `helper`.
pub(super) async fn coordinate(rig: &Rig, app: &axum::Router, coordinator: &str, helper: &str) -> String {
    let env = rig.environment("cloud").await;
    let helper = json!({"name": helper, "model": "claude-haiku-5-5"});
    let (_, helper) = send_to(app, request("POST", "/v1/agents", Auth::Key(KEY), Some(helper))).await;
    let coord = json!({
        "name": coordinator, "model": "claude-haiku-5-5",
        "multiagent": {"type": "coordinator", "agents": [{"type": "agent", "id": helper["id"], "version": helper["version"]}]},
    });
    let (_, coord) = send_to(app, request("POST", "/v1/agents", Auth::Key(KEY), Some(coord))).await;
    let body = json!({"agent": coord["id"], "environment_id": env});
    let (_, created) = send_to(app, request("POST", "/v1/sessions", Auth::Key(KEY), Some(body))).await;
    created["id"].as_str().unwrap().to_owned()
}

/// Whether a request of `agent`'s held `text` in one block.
pub(super) fn heard(model: &Scripted, agent: &str, text: &str) -> bool {
    let asked = model.asked.lock();
    let mut blocks =
        asked.iter().filter(|r| r.agent == agent).flat_map(|r| &r.messages).flat_map(|m| &m.content);
    blocks.any(|b| matches!(b, Block::Text { text: said } if said.contains(text)))
}

#[tokio::test]
async fn a_cut_off_response_is_continued_in_the_same_turn() {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Cut("part one", Some("bash")), Say::Text("part two")]);
    let (app, _worker) = worker(&rig, model.clone(), Tune::default()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, toolset(ALLOW)).await;
    send(&app, &s, message("hello")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(
        types(&events),
        [
            "session.status_running",
            "session.thread_status_running",
            "user.message",
            "span.model_request_start",
            "agent.thinking",
            "agent.message",
            "span.model_request_end",
            "span.model_request_start",
            "agent.message",
            "span.model_request_end",
            "session.thread_status_idle",
            "session.usage",
            "session.status_idle"
        ],
        "one turn, the call it cut off not run"
    );
    assert_eq!(stops(&events, "session.thread_status_idle"), ["end_turn"]);
    assert_eq!(stops(&events, "session.status_idle"), ["end_turn"]);

    {
        let asked = model.asked.lock();
        assert_eq!(asked.len(), 2);
        let again = &asked[1].messages;
        assert_eq!(
            again.iter().map(|m| m.role).collect::<Vec<_>>(),
            [Role::User, Role::Assistant, Role::User]
        );
        assert_eq!(
            again[1].content,
            [Block::Thinking { thinking: String::new(), signature: "sig".into() }, Block::text("part one")],
            "the reply as it stands, its signed thinking unchanged and no call it cut off"
        );
        assert_eq!(
            again[2].content,
            [Block::text(CONTINUE)],
            "then a user turn asking for the rest, no prefill"
        );
    }

    // Each call's usage counts: 10 input and 2 output tokens a call.
    let (_, got) = send_to(&app, request("GET", &format!("/v1/sessions/{s}"), Auth::Key(KEY), None)).await;
    assert_eq!(got["usage"]["input_tokens"], 20);
    assert_eq!(got["usage"]["output_tokens"], 4);
    let ends: Vec<&Value> = events
        .iter()
        .filter(|e| e["type"] == "span.model_request_end")
        .map(|e| &e["model_usage"]["output_tokens"])
        .collect();
    assert_eq!(ends, [2, 2]);
}

#[tokio::test]
async fn a_turn_that_keeps_being_cut_off_stops_with_retries_exhausted() {
    let Some(rig) = Rig::new().await else { return };
    let cut = || Say::Cut("more", None);
    let model = Scripted::new(vec![cut(), cut(), cut(), Say::Text("next turn")]);
    let (app, _worker) = worker(&rig, model.clone(), Tune { continuations: 2, ..Tune::default() }).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hello")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(model.asked.lock().len(), 3, "the call, then its two continuations");
    let error = events.iter().find(|e| e["type"] == "session.error").expect("an error naming the cause");
    let said = error["error"]["message"].as_str().unwrap();
    assert!(said.contains("maximum output length") && said.contains("AGENTD_MAX_CONTINUATIONS"), "{said}");
    assert_eq!(stops(&events, "session.thread_status_idle"), ["retries_exhausted"]);
    assert_eq!(stops(&events, "session.status_idle"), ["retries_exhausted"], "never end_turn");
    let (_, got) = send_to(&app, request("GET", &format!("/v1/sessions/{s}"), Auth::Key(KEY), None)).await;
    assert_eq!(got["usage"]["output_tokens"], 6, "every continuation's usage counts");

    // The next turn starts its own count, and its model reads the stopped
    // reply with no request to continue it.
    send(&app, &s, message("again")).await;
    let events = events_until(&app, &s, "session.status_idle", 2).await;
    assert_eq!(stops(&events, "session.status_idle"), ["retries_exhausted", "end_turn"]);
    let asked = model.asked.lock();
    let last = asked.last().unwrap().messages.last().unwrap();
    assert_eq!(last.content, [Block::text("again")]);
}

#[tokio::test]
async fn a_call_s_output_cap_is_the_model_s_own_maximum_when_lower_than_the_unstreamed_cap() {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("one"), Say::Text("two")]);
    *model.max_output.lock() = Some(9_000);
    let (app, _worker) = worker(&rig, model.clone(), Tune { max_tokens: None, ..Tune::default() }).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hello")).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    *model.max_output.lock() = None;
    send(&app, &s, message("again")).await;
    events_until(&app, &s, "session.status_idle", 2).await;
    let caps: Vec<u32> = model.asked.lock().iter().map(|r| r.max_tokens).collect();
    assert_eq!(caps, [9_000, UNSTREAMED_MAX_TOKENS], "the model list's max_tokens, else the unstreamed cap");
}

#[tokio::test]
async fn an_output_cap_that_cannot_be_read_is_logged_and_the_unstreamed_one_is_sent() {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("one")]);
    *model.max_output.lock() = Some(9_000);
    *model.unread.lock() = [false, true].into();
    let (lines, _guard) = test_support::LogLines::capture();
    let (app, _worker) = worker(&rig, model.clone(), Tune { max_tokens: None, ..Tune::default() }).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hello")).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(model.asked.lock()[0].max_tokens, UNSTREAMED_MAX_TOKENS);
    let logged = lines.holding("loop: a read of the model's limits failed");
    assert_eq!(logged.len(), 1, "{logged:?}");
    let fields = ["level", "model", "code", "error"].map(|f| logged[0][f].as_str().unwrap());
    assert_eq!(fields, ["WARN", "claude-haiku-5-5", "503", "503: the list is down"]);
}

#[tokio::test]
async fn a_helper_s_continued_reply_reaches_its_coordinator_whole() {
    let Some(rig) = Rig::new().await else { return };
    let name = format!("helper-{}", super::common::stamp());
    let coordinator = format!("coord-{}", super::common::stamp());
    let model = Scripted::per_agent(vec![
        (
            coordinator.clone(),
            vec![
                Say::Tool("create_agent", json!({"agent_name": name, "task": "extract"})),
                Say::Text("waiting"),
                Say::Text("all done"),
            ],
        ),
        (name.clone(), vec![Say::Cut("rows 1-40, ", None), Say::Text("rows 41-80")]),
    ]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let s = coordinate(&rig, &app, &coordinator, &name).await;
    send(&app, &s, message("run it")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    assert!(
        heard(&model, &coordinator, "rows 1-40, rows 41-80"),
        "the coordinator hears both parts of the helper's reply"
    );
}

#[tokio::test]
async fn a_helper_s_reply_continued_across_a_compaction_reaches_its_coordinator_whole() {
    // The checkpoint covers the reply's first part: the helper reads its thread whole.
    let Some(rig) = Rig::new().await else { return };
    let name = format!("helper-{}", super::common::stamp());
    let coordinator = format!("coord-{}", super::common::stamp());
    let model = Scripted::per_agent(vec![
        (
            coordinator.clone(),
            vec![
                Say::Tool("create_agent", json!({"agent_name": name, "task": "extract"})),
                Say::Text("waiting"),
                Say::Text("all done"),
            ],
        ),
        (
            name.clone(),
            vec![
                Say::Cut("rows 1-20, ", None),
                Say::Cut("rows 21-40, ", None),
                Say::Cut("rows 41-60, ", None),
                Say::Text("rows 61-80"),
            ],
        ),
    ]);
    *model.window.lock() = 2_000;
    *model.input.lock() = 1_700;
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let s = coordinate(&rig, &app, &coordinator, &name).await;
    send(&app, &s, message("run it")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let compacted = model.asked.lock().iter().filter(|r| r.agent == name && r.compact.is_some()).count();
    assert!(compacted >= 1, "the helper compacts inside its reply: {compacted}");
    let whole = "rows 1-20, rows 21-40, rows 41-60, rows 61-80";
    assert!(heard(&model, &coordinator, whole), "the coordinator hears every part of the helper's reply");
}
