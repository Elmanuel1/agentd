//! The loop's events in the order a session stream sends them: the log's
//! commit order, which the change feed carries to the stream.

use serde_json::json;

use super::common::Rig;
use super::{Say, Scripted, events_until, message, on_loop, send, session, types};

#[tokio::test]
async fn a_turn_s_usage_snapshot_comes_before_its_idle() {
    // Live's stream ends a turn with the thread's idle, `session.usage`, then the session's idle (probe 2026-11-10).
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("hi there")]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hello")).await;
    let got = events_until(&app, &s, "session.status_idle", 1).await;
    let types = types(&got);
    let tail: Vec<&str> = types.iter().rev().take(3).rev().copied().collect();
    assert_eq!(tail, ["session.thread_status_idle", "session.usage", "session.status_idle"], "{types:?}");
    let usage = &got[got.len() - 2];
    assert_eq!(usage["usage"]["input_tokens"], 10);
    assert!(usage.get("budget").is_none(), "no budget, no `budget` key");
}
