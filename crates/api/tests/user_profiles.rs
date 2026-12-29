//! User profiles over HTTP, and the session a profile is named on. Gated by
//! `AGENTD_PG_TESTS=1` and `AGENTD_AWS_ENDPOINT`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use axum::http::{HeaderValue, StatusCode};
use common::{Auth, KEY, KEY_B, Rig, request, send_to};
use serde_json::{Value, json};

const HEADER: &str = "anthropic-user-profile-id";
const PROFILES: &str = "/v1/user_profiles";

/// The body of a session on a new agent and environment.
async fn session_body(rig: &Rig) -> Value {
    let env = json!({"name": "p-env", "config": {"type": "self_hosted"}});
    let (st, env) = rig.call("POST", "/v1/environments", Auth::Key(KEY), Some(env)).await;
    assert_eq!(st, StatusCode::OK, "{env}");
    let agent = json!({"name": "p-agent", "model": "claude-sonnet-4-6"});
    let (st, agent) = rig.call("POST", "/v1/agents", Auth::Key(KEY), Some(agent)).await;
    assert_eq!(st, StatusCode::OK, "{agent}");
    json!({"agent": agent["id"], "environment_id": env["id"]})
}

/// Create a session with one profile header per value of `profiles`.
async fn start(rig: &Rig, body: &Value, profiles: &[&str]) -> (StatusCode, Value) {
    let mut req = request("POST", "/v1/sessions", Auth::Key(KEY), Some(body.clone()));
    for profile in profiles {
        req.headers_mut().append(HEADER, HeaderValue::from_str(profile).unwrap());
    }
    send_to(&rig.app, req).await
}

async fn profile(rig: &Rig) -> String {
    let (st, made) = rig.call("POST", PROFILES, Auth::Key(KEY), Some(json!({}))).await;
    assert_eq!(st, StatusCode::OK, "{made}");
    made["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_profile_is_made_read_changed_listed_and_deleted() {
    // UP-1, UP-2, UP-5, UP-6, UP-8, UP-9, UP-10.
    let Some(rig) = Rig::new().await else { return };
    let body = json!({"name": "Ada", "external_user_details": {"reference_id": "u1"}});
    let (st, made) = rig.call("POST", PROFILES, Auth::Key(KEY), Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{made}");
    assert_eq!(made["type"], "user_profile");
    let uri = format!("{PROFILES}/{}", made["id"].as_str().unwrap());
    let (st, read) = rig.call("GET", &uri, Auth::Key(KEY_B), None).await;
    assert_eq!((st, &read), (StatusCode::OK, &made), "another workspace of the organization reads it");

    let change = json!({"metadata": {"plan": "pro"}});
    let (st, changed) = rig.call("POST", &uri, Auth::Key(KEY), Some(change)).await;
    assert_eq!(st, StatusCode::OK, "{changed}");
    assert_eq!(changed["metadata"], json!({"plan": "pro"}));
    assert_eq!(changed["name"], "Ada");

    let (st, page) = rig.call("GET", PROFILES, Auth::Key(KEY), None).await;
    assert_eq!(st, StatusCode::OK, "{page}");
    assert_eq!(page, json!({"data": [changed], "next_page": null}));

    let (st, deleted) = rig.call("DELETE", &uri, Auth::Key(KEY), None).await;
    assert_eq!(st, StatusCode::OK, "{deleted}");
    let id = &made["id"];
    assert_eq!(deleted, json!({"id": id, "type": "user_profile_deleted", "user_profile_id": id}));
    let (st, gone) = rig.call("GET", &uri, Auth::Key(KEY), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    assert_eq!(gone["error"]["type"], "not_found_error");
}

#[tokio::test]
async fn a_beta_header_does_not_change_a_profile_s_shape() {
    // UP-24.
    let Some(rig) = Rig::new().await else { return };
    let uri = format!("{PROFILES}/{}", profile(&rig).await);
    let mut shapes = Vec::new();
    for beta in [None, Some("user-profiles-2026-03-24"), Some("user-profiles-2026-09-04")] {
        let mut req = request("GET", &uri, Auth::Key(KEY), None);
        req.headers_mut().remove("anthropic-beta");
        if let Some(beta) = beta {
            req.headers_mut().insert("anthropic-beta", HeaderValue::from_static(beta));
        }
        let (st, body) = send_to(&rig.app, req).await;
        assert_eq!(st, StatusCode::OK, "{beta:?}: {body}");
        shapes.push(body);
    }
    assert!(shapes.iter().all(|s| *s == shapes[0]), "{shapes:?}");
}

#[tokio::test]
async fn a_session_keeps_the_profile_its_create_names() {
    // UP-13, UP-15, UP-17.
    let Some(rig) = Rig::new().await else { return };
    let body = session_body(&rig).await;
    let id = profile(&rig).await;
    let (st, session) = start(&rig, &body, &[&id]).await;
    assert_eq!(st, StatusCode::OK, "{session}");
    assert_eq!(session["user_profile_id"], id.as_str());

    rig.call("DELETE", &format!("{PROFILES}/{id}"), Auth::Key(KEY), None).await;
    let uri = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
    let (_, read) = rig.call("GET", &uri, Auth::Key(KEY), None).await;
    assert_eq!(read["user_profile_id"], id.as_str(), "the profile's delete leaves its sessions");

    let (st, unnamed) = start(&rig, &body, &[]).await;
    assert_eq!(st, StatusCode::OK, "{unnamed}");
    assert!(unnamed.get("user_profile_id").is_none(), "{unnamed}");
}

#[tokio::test]
async fn a_session_is_not_made_for_a_profile_that_is_not_there() {
    // UP-14.
    let Some(rig) = Rig::new().await else { return };
    let stranger = profile(&Rig::new().await.unwrap()).await;
    let body = session_body(&rig).await;
    let (id, deleted) = (profile(&rig).await, profile(&rig).await);
    rig.call("DELETE", &format!("{PROFILES}/{deleted}"), Auth::Key(KEY), None).await;
    for named in [vec![""], vec!["ada"], vec![stranger.as_str()], vec![deleted.as_str()], vec![&id, &id]] {
        let (st, refused) = start(&rig, &body, &named).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{named:?}: {refused}");
        assert_eq!(refused["error"]["type"], "invalid_request_error", "{named:?}");
    }
    let (_, sessions) = rig.call("GET", "/v1/sessions", Auth::Key(KEY), None).await;
    assert_eq!(sessions["data"], json!([]), "no refused create leaves a session");
}

#[tokio::test]
async fn a_session_s_body_cannot_name_a_profile() {
    // UP-16.
    let Some(rig) = Rig::new().await else { return };
    let body = session_body(&rig).await;
    let id = profile(&rig).await;
    let mut named = body.clone();
    named["user_profile_id"] = json!(id);
    let (st, refused) = start(&rig, &named, &[]).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{refused}");

    let (_, session) = start(&rig, &body, &[]).await;
    let uri = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
    let (st, refused) = rig.call("POST", &uri, Auth::Key(KEY), Some(json!({"user_profile_id": id}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{refused}");
}
