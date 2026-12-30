//! The name each kind of model call gives the provider: the session's user
//! profile, or the session itself.

use std::collections::HashMap;

use axum::Router;
use axum::http::StatusCode;
use serde_json::{Value, json};
use test_support::user_profile_scenarios;

use super::common::{self, Auth, KEY, Rig, request, send_to};
use super::{Say, Scripted, events_until, message, on_loop, send};

const HAIKU: &str = "claude-haiku-5-5";

async fn made(app: &Router, uri: &str, body: Value) -> Value {
    let (st, made) = send_to(app, request("POST", uri, Auth::Key(KEY), Some(body))).await;
    assert_eq!(st, StatusCode::OK, "{made}");
    made
}

/// A session of `agent` for the scenario's profile, and the name its calls must give.
async fn session_for(
    app: &Router,
    env: &str,
    agent: &Value,
    (profile, user_id): (&str, &str),
) -> (String, String) {
    let mut body = json!({"agent": agent["id"], "environment_id": env});
    if user_id == "present" {
        body["metadata"] = json!({"user_id": "ada"});
    }
    if profile == "none" {
        let session = made(app, "/v1/sessions", body).await["id"].as_str().unwrap().to_owned();
        return (session.clone(), session);
    }
    let person = json!({
        "name": "canary-name",
        "external_user_details": {"email_hash": "canary-email", "reference_id": "canary-reference"},
        "metadata": {"canary-key": "canary-value"},
    });
    let person = made(app, "/v1/user_profiles", person).await["id"].as_str().unwrap().to_owned();
    let mut create = request("POST", "/v1/sessions", Auth::Key(KEY), Some(body));
    create.headers_mut().insert("anthropic-user-profile-id", person.parse().unwrap());
    let (st, session) = send_to(app, create).await;
    assert_eq!(st, StatusCode::OK, "{session}");
    if profile == "deleted-since" {
        let uri = format!("/v1/user_profiles/{person}");
        let (st, _) = send_to(app, request("DELETE", &uri, Auth::Key(KEY), None)).await;
        assert_eq!(st, StatusCode::OK);
    }
    (session["id"].as_str().unwrap().to_owned(), person)
}

#[tokio::test]
async fn naming_scenarios() {
    // Each provider's own tests check the field the name goes in, and that Bedrock is sent none.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    let cases: Vec<(&str, &str)> = ["kept", "deleted-since", "none"]
        .into_iter()
        .flat_map(|profile| [(profile, "absent"), (profile, "present")])
        .collect();
    let stamp = common::stamp();
    let grade = json!({"result": "satisfied", "criteria": [{"criterion": "Poem", "met": true, "finding": "It is one."}]});
    let grade: &'static str = Box::leak(grade.to_string().into_boxed_str());
    let helper = format!("helper-{stamp}");
    let coordinator = |i: usize| format!("coord-{stamp}-{i}");
    let mut scripts = vec![
        (helper.clone(), cases.iter().map(|_| Say::Text("done by the helper")).collect()),
        ("grader".to_owned(), cases.iter().map(|_| Say::Text(grade)).collect()),
    ];
    for i in 0..cases.len() {
        let delegate = Say::Tool("create_agent", json!({"agent_name": helper, "task": "write it"}));
        let replies = ["the helper is on it", "the poem is written", "summary"].map(Say::Text);
        scripts.push((coordinator(i), [delegate].into_iter().chain(replies).collect()));
    }
    let model = Scripted::per_agent(scripts);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let helping = made(&app, "/v1/agents", json!({"name": helper, "model": HAIKU})).await;

    // Whether every call of a kind gave the name it must, by case and kind.
    let mut named: HashMap<(&str, &str, &str), bool> = HashMap::new();
    for (i, case) in cases.iter().enumerate() {
        let agent = json!({
            "name": coordinator(i), "model": HAIKU,
            "multiagent": {"type": "coordinator", "agents": [{"type": "agent", "id": helping["id"], "version": helping["version"]}]},
        });
        let agent = made(&app, "/v1/agents", agent).await;
        let (session, name) = session_for(&app, &env, &agent, *case).await;
        model.asked.lock().clear();
        let outcome = json!({"events": [{"type": "user.define_outcome", "description": "Write a poem.", "rubric": {"type": "text", "content": "### Poem\nA poem."}, "max_iterations": 2}]});
        let (st, body) = send(&app, &session, outcome).await;
        assert_eq!(st, StatusCode::OK, "{body}");
        events_until(&app, &session, "session.status_idle", 1).await;
        for asked in model.asked.lock().iter() {
            let call = match asked.agent.as_str() {
                "grader" => "grader",
                agent if agent == helper => "helper-agent",
                _ => "agent",
            };
            *named.entry((case.0, case.1, call)).or_insert(true) &= asked.end_user == name;
            assert!(!format!("{asked:?}").contains("canary"), "UP-21: only the ID leaves");
        }
    }

    // A window the third message crowds, so the thread compacts.
    *model.window.lock() = 2_000;
    *model.input.lock() = 1_700;
    for case in &cases {
        let agent = json!({"name": format!("compacts-{}", common::stamp()), "model": HAIKU});
        let agent = made(&app, "/v1/agents", agent).await;
        let (session, name) = session_for(&app, &env, &agent, *case).await;
        model.asked.lock().clear();
        for (i, text) in ["one", "two", "three"].into_iter().enumerate() {
            send(&app, &session, message(text)).await;
            events_until(&app, &session, "session.status_idle", i + 1).await;
        }
        for asked in model.asked.lock().iter().filter(|r| r.compact.is_some()) {
            *named.entry((case.0, case.1, "compaction")).or_insert(true) &= asked.end_user == name;
        }
    }

    let rows = user_profile_scenarios("naming");
    assert_eq!(rows.len(), 72);
    for row in rows {
        let call = (row["profile"], row["user-id-in-metadata"], row["call"]);
        assert_eq!(named.get(&call), Some(&true), "{}: {call:?}", row["ID"]);
    }
}
