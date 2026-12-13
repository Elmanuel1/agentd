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
use super::{ALLOW, Say, Scripted, Tune, events_until, message, send, session, toolset, types, worker};

fn stops<'a>(events: &'a [Value], kind: &str) -> Vec<&'a Value> {
    events.iter().filter(|e| e["type"] == kind).map(|e| &e["stop_reason"]["type"]).collect()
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
