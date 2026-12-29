//! User profiles over HTTP, and the session a profile is named on. Gated by
//! `AGENTD_PG_TESTS=1` and `AGENTD_AWS_ENDPOINT`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use axum::body::Body;
use axum::http::{HeaderValue, Request, StatusCode};
use common::{Auth, KEY, KEY_B, Rig, SCOPE, request, send_to};
use serde_json::{Value, json};
use test_support::{LogLines, user_profile_scenarios};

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

/// `req` with `beta` as its only beta header, or with none.
fn with_beta(mut req: Request<Body>, beta: Option<&'static str>) -> Request<Body> {
    req.headers_mut().remove("anthropic-beta");
    if let Some(beta) = beta {
        req.headers_mut().insert("anthropic-beta", HeaderValue::from_static(beta));
    }
    req
}

/// The names of a value's fields, at every depth.
fn shape(value: &Value) -> Value {
    match value {
        Value::Object(fields) => fields.iter().map(|(k, v)| (k.clone(), shape(v))).collect(),
        Value::Array(items) => items.iter().map(shape).collect(),
        _ => Value::Null,
    }
}

#[tokio::test]
async fn a_beta_header_does_not_change_a_profile_s_shape() {
    // UP-24.
    let Some(rig) = Rig::new().await else { return };
    let mut shapes = Vec::new();
    for beta in [
        None,
        Some("user-profiles-2026-03-24"),
        Some("user-profiles-2026-08-18"),
        Some("user-profiles-2026-09-04"),
    ] {
        let uri = format!("{PROFILES}/{}", profile(&rig).await);
        let mut answers = Vec::new();
        for (method, uri, body) in [
            ("POST", PROFILES, Some(json!({}))),
            ("GET", &uri, None),
            ("POST", &uri, Some(json!({"name": "Ada"}))),
            ("GET", &format!("{PROFILES}?limit=1"), None),
            ("DELETE", &uri, None),
        ] {
            let req = with_beta(request(method, uri, Auth::Key(KEY), body), beta);
            let (st, body) = send_to(&rig.app, req).await;
            assert_eq!(st, StatusCode::OK, "{beta:?} {method} {uri}: {body}");
            answers.push(shape(&body));
        }
        shapes.push(answers);
    }
    assert!(shapes.iter().all(|s| *s == shapes[0]), "{shapes:?}");

    let unknown = with_beta(request("GET", PROFILES, Auth::Key(KEY), None), Some("user-profiles-2027-01-01"));
    let (st, refused) = send_to(&rig.app, unknown).await;
    assert_eq!((st, &refused["error"]["type"]), (StatusCode::BAD_REQUEST, &json!("invalid_request_error")));
}

#[tokio::test]
async fn reach_scenarios() {
    let Some(rig) = Rig::new().await else { return };
    let other = Rig::new().await.unwrap();
    let rows = user_profile_scenarios("reach");
    assert_eq!(rows.len(), 54);
    for row in rows {
        let id = row["ID"];
        let owner = if row["profile"] == "other-organization" { &other } else { &rig };
        let made = profile(owner).await;
        let uri = format!("{PROFILES}/{made}");
        if row["profile"] == "deleted" {
            rig.call("DELETE", &uri, Auth::Key(KEY), None).await;
        }
        let characters = "0".repeat(33);
        let named = match row["profile"] {
            "own" | "other-workspace" | "other-organization" | "deleted" => made.clone(),
            "never-made" => format!("uprof_{}", &characters[..24]),
            "wrong-prefix" => made.replace("uprof_", "sesn_"),
            "19-chars" => format!("uprof_{}", &characters[..19]),
            "33-chars" => format!("uprof_{characters}"),
            "other-character" => format!("uprof_{}-", &characters[..23]),
            other => panic!("{other}"),
        };
        let key = if row["profile"] == "other-workspace" { KEY_B } else { KEY };
        let (method, body) = match row["op"] {
            "retrieve" => ("GET", None),
            "update" => ("POST", Some(json!({"name": "Ada"}))),
            "delete" => ("DELETE", None),
            other => panic!("{other}"),
        };
        let beta = (row["beta"] == "sent").then_some("user-profiles-2026-09-04");
        let req = with_beta(request(method, &format!("{PROFILES}/{named}"), Auth::Key(key), body), beta);
        let (st, answer) = send_to(&rig.app, req).await;
        let expected = row["Expect"];
        assert!(expected.starts_with(&format!("`{}`", st.as_u16())), "{id}: {st} {answer}");
        if st != StatusCode::OK {
            let refused = answer["error"]["type"].as_str().unwrap();
            assert!(expected.contains(refused), "{id}: {answer}");
            let mut fields: Vec<&String> = answer.as_object().unwrap().keys().collect();
            fields.sort_unstable();
            assert_eq!(fields, ["error", "request_id", "type"], "{id}");
        }
        let deleted = row["profile"] == "deleted" || (st == StatusCode::OK && method == "DELETE");
        let (after, read) = owner.call("GET", &uri, Auth::Key(KEY), None).await;
        assert_eq!(after == StatusCode::NOT_FOUND, deleted, "{id}: {read}");
        if !deleted {
            let name = if st == StatusCode::OK && method == "POST" { json!("Ada") } else { Value::Null };
            assert_eq!(read["name"], name, "{id}");
        }
    }
}

#[tokio::test]
async fn an_update_of_a_missing_profile_is_a_404_unless_its_body_is_refused() {
    // UP-9.
    let Some(rig) = Rig::new().await else { return };
    let uri = format!("{PROFILES}/uprof_{}", "0".repeat(24));
    for (body, status) in [
        (json!({"name": "Ada"}), StatusCode::NOT_FOUND),
        (json!({"metadata": null}), StatusCode::NOT_FOUND),
        (json!({"name": ""}), StatusCode::BAD_REQUEST),
        (json!({"external_user_details": {"country": null}}), StatusCode::BAD_REQUEST),
        (json!({"external_user_details": null}), StatusCode::BAD_REQUEST),
        (json!({"external_id": "x"}), StatusCode::BAD_REQUEST),
        (json!({"metadata": {"k": null}}), StatusCode::BAD_REQUEST),
    ] {
        let (st, refused) = rig.call("POST", &uri, Auth::Key(KEY), Some(body.clone())).await;
        assert_eq!(st, status, "{body}: {refused}");
    }
}

#[tokio::test]
async fn a_work_token_and_an_environment_key_reach_no_profile() {
    // UP-27.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("self_hosted").await;
    let token = rig.token(&rig.session(&env, json!({})).await);
    let key = rig.environment_key(&env).await;
    let uri = format!("{PROFILES}/{}", profile(&rig).await);
    for (method, uri, body) in [
        ("POST", PROFILES, Some(json!({}))),
        ("GET", PROFILES, None),
        ("GET", &uri, None),
        ("POST", &uri, Some(json!({"name": "Mallory"}))),
        ("DELETE", &uri, None),
    ] {
        for (auth, status, kind) in [
            (Auth::Bearer(&token), StatusCode::UNAUTHORIZED, "authentication_error"),
            (Auth::Bearer(&key), StatusCode::FORBIDDEN, "permission_error"),
            (Auth::Key(&key), StatusCode::UNAUTHORIZED, "authentication_error"),
        ] {
            let (st, refused) = rig.call(method, uri, auth, body.clone()).await;
            assert_eq!((st, refused["error"]["type"].as_str()), (status, Some(kind)), "{method} {uri}");
            assert!(status != StatusCode::FORBIDDEN || refused["error"]["message"] == SCOPE, "{refused}");
        }
    }
    let (_, page) = rig.call("GET", PROFILES, Auth::Key(KEY), None).await;
    assert_eq!(page["data"].as_array().unwrap().len(), 1, "none was made or deleted");
    assert_eq!(page["data"][0]["name"], Value::Null, "or changed");
}

#[tokio::test]
async fn no_log_line_holds_what_a_profile_says_of_a_person() {
    // UP-22.
    let Some(rig) = Rig::new().await else { return };
    let (lines, _guard) = LogLines::capture();
    let body = |suffix: &str| {
        json!({
            "name": format!("canary-name{suffix}"),
            "external_user_details": {"email_hash": "canary-email", "reference_id": "canary-reference"},
            "metadata": {"canary-key": "canary-value"},
        })
    };
    let (st, made) = rig.call("POST", PROFILES, Auth::Key(KEY), Some(body(""))).await;
    assert_eq!(st, StatusCode::OK, "{made}");
    let uri = format!("{PROFILES}/{}", made["id"].as_str().unwrap());
    let (st, _) = rig.call("POST", &uri, Auth::Key(KEY), Some(body("2"))).await;
    assert_eq!(st, StatusCode::OK);
    let too_long = json!({"metadata": {"canary-key".repeat(7): "canary-value"}});
    for refused in [body(&"x".repeat(256)), too_long] {
        let (st, _) = rig.call("POST", &uri, Auth::Key(KEY), Some(refused)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
    }
    tracing::info!("the capture is on");
    let text = lines.text();
    assert!(text.contains("the capture is on"));
    let leaked: Vec<&str> = text.lines().filter(|l| l.contains("canary")).collect();
    assert!(leaked.is_empty(), "{leaked:?}");
}

/// A deployment of `body`'s agent, run by hand with `profiles` as its headers: the session it makes.
async fn deployed(rig: &Rig, body: &Value, profiles: &[&str]) -> Value {
    let mut deployment = body.clone();
    deployment["name"] = json!("p-deployment");
    deployment["schedule"] = json!({"type": "cron", "expression": "0 0 1 1 *", "timezone": "UTC"});
    deployment["initial_events"] =
        json!([{"type": "user.message", "content": [{"type": "text", "text": "run"}]}]);
    let (st, made) = rig.call("POST", "/v1/deployments", Auth::Key(KEY), Some(deployment)).await;
    assert_eq!(st, StatusCode::OK, "{made}");
    let uri = format!("/v1/deployments/{}/run", made["id"].as_str().unwrap());
    let mut req = request("POST", &uri, Auth::Key(KEY), None);
    for profile in profiles {
        req.headers_mut().append(HEADER, HeaderValue::from_str(profile).unwrap());
    }
    let (st, run) = send_to(&rig.app, req).await;
    assert_eq!(st, StatusCode::OK, "{run}");
    let uri = format!("/v1/sessions/{}", run["session_id"].as_str().unwrap());
    rig.call("GET", &uri, Auth::Key(KEY), None).await.1
}

#[tokio::test]
async fn start_scenarios() {
    let Some(rig) = Rig::new().await else { return };
    let stranger = profile(&Rig::new().await.unwrap()).await;
    let base = session_body(&rig).await;
    let (own, deleted) = (profile(&rig).await, profile(&rig).await);
    rig.call("DELETE", &format!("{PROFILES}/{deleted}"), Auth::Key(KEY), None).await;
    let (_, elsewhere) = rig.call("POST", PROFILES, Auth::Key(KEY_B), Some(json!({}))).await;
    let elsewhere = elsewhere["id"].as_str().unwrap();
    let never = format!("uprof_{}", "0".repeat(24));
    let count = async || {
        let (_, page) = rig.call("GET", "/v1/sessions?limit=100", Auth::Key(KEY), None).await;
        page["data"].as_array().unwrap().len()
    };
    let rows = user_profile_scenarios("start");
    assert_eq!(rows.len(), 26);
    for row in rows {
        let id = row["ID"];
        let headers: Vec<&str> = match row["header"] {
            "absent" => vec![],
            "own" => vec![&own],
            "other-workspace" => vec![elsewhere],
            "empty" => vec![""],
            "malformed" => vec!["ada"],
            "twice" => vec![&own, &own],
            "never-made" => vec![&never],
            "deleted" => vec![&deleted],
            "other-organization" => vec![&stranger],
            other => panic!("{other}"),
        };
        let mut body = base.clone();
        if row["user-id-in-metadata"] == "present" {
            body["metadata"] = json!({"user_id": "ada"});
        }
        if row["body"] == "user_profile_id" {
            body["user_profile_id"] = json!(own);
        }
        let before = count().await;
        let session = match row["origin"] {
            "deployment" => deployed(&rig, &body, &headers).await,
            _ => {
                let (st, answer) = start(&rig, &body, &headers).await;
                if row["Expect"].starts_with("`400`") {
                    assert_eq!(st, StatusCode::BAD_REQUEST, "{id}: {answer}");
                    assert_eq!(answer["error"]["type"], "invalid_request_error", "{id}");
                    assert_eq!(count().await, before, "{id}");
                    continue;
                }
                assert_eq!(st, StatusCode::OK, "{id}: {answer}");
                answer
            }
        };
        assert_eq!(session["type"], "session", "{id}: {session}");
        let named = session.get("user_profile_id").and_then(Value::as_str);
        assert_eq!(named, headers.first().copied(), "{id}");
    }
}

#[tokio::test]
async fn a_deployment_run_by_hand_ignores_the_header() {
    // UP-15.
    let Some(rig) = Rig::new().await else { return };
    let body = session_body(&rig).await;
    let session = deployed(&rig, &body, &[&profile(&rig).await]).await;
    assert_eq!(session["type"], "session", "{session}");
    assert!(session.get("user_profile_id").is_none(), "{session}");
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

    let uri = format!("/v1/sessions/{}", session["id"].as_str().unwrap());
    let mut update = request("POST", &uri, Auth::Key(KEY), Some(json!({"title": "renamed"})));
    let another = profile(&rig).await;
    update.headers_mut().insert(HEADER, HeaderValue::from_str(&another).unwrap());
    let (st, updated) = send_to(&rig.app, update).await;
    assert_eq!((st, &updated["title"]), (StatusCode::OK, &json!("renamed")), "{updated}");
    assert_eq!(updated["user_profile_id"], id.as_str(), "an update's header changes nothing");
    let (_, listed) = rig.call("GET", "/v1/sessions", Auth::Key(KEY), None).await;
    assert_eq!(listed["data"][0]["user_profile_id"], id.as_str());

    rig.call("DELETE", &format!("{PROFILES}/{id}"), Auth::Key(KEY), None).await;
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
