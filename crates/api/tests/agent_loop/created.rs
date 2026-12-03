//! A session created with `initial_events`: live returns it `running`, and its
//! first turn still writes `session.status_running` (live probe, 2026-12-03).

use axum::http::StatusCode;
use serde_json::json;

use super::common::{Auth, KEY, Rig, request, send_to, stamp};
use super::{Say, Scripted, Tune, events_until, hooks, types, webhooks_about, worker};

#[tokio::test]
async fn a_session_created_with_events_is_running_and_its_first_turn_starts_the_run() {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("ok")]);
    let (app, _worker) = worker(&rig, model, Tune { hooks: Some(hooks(&rig)), ..Tune::default() }).await;
    let env = rig.environment("cloud").await;
    let agent = json!({"name": format!("created-{}", stamp()), "model": "claude-haiku-4-5"});
    let (st, agent) = send_to(&app, request("POST", "/v1/agents", Auth::Key(KEY), Some(agent))).await;
    assert_eq!(st, StatusCode::OK, "{agent}");
    let hi = json!({"type": "user.message", "content": [{"type": "text", "text": "hi"}]});
    let body = json!({"agent": agent["id"], "environment_id": env, "initial_events": [hi]});
    let (st, s) = send_to(&app, request("POST", "/v1/sessions", Auth::Key(KEY), Some(body))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    assert_eq!(s["status"], "running", "created directly in the running status");
    let id = s["id"].as_str().unwrap();
    let events = events_until(&app, id, "session.status_idle", 1).await;
    assert_eq!(
        types(&events),
        [
            "session.status_running",
            "session.thread_status_running",
            "user.message",
            "span.model_request_start",
            "agent.message",
            "span.model_request_end",
            "session.thread_status_idle",
            "session.usage",
            "session.status_idle"
        ]
    );
    assert_eq!(webhooks_about(id).await, ["session.status_run_started", "session.status_idled"]);
}
