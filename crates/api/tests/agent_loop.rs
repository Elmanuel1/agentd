//! The loop end to end: the composed app over live Postgres and LocalStack,
//! a loop worker over the same stores, and a scripted model in process.
//! Gated by `AGENTD_PG_TESTS=1` and `AGENTD_AWS_ENDPOINT`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;
#[path = "agent_loop/compact.rs"]
mod compact;
#[path = "agent_loop/context_full.rs"]
mod context_full;
#[path = "agent_loop/created.rs"]
mod created;
#[path = "agent_loop/cutoff.rs"]
mod cutoff;
#[path = "agent_loop/interrupt.rs"]
mod interrupt;
#[path = "agent_loop/mcp.rs"]
mod mcp;
#[path = "agent_loop/naming.rs"]
mod naming;
#[path = "agent_loop/outcome.rs"]
mod outcome;
#[path = "agent_loop/stream.rs"]
mod stream;
#[path = "agent_loop/threads.rs"]
mod threads;
#[path = "agent_loop/trace.rs"]
mod trace;

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use api::config::Role;
use axum::Router;
use axum::http::StatusCode;
use common::{Auth, KEY, Rig, Streaming, request, send_to};
use engine::model::budget::{Admit, ModelBudget, NativeModelBudget, Unlimited};
use engine::model::retry::Retry;
use engine::model::{
    Block, CompactionMode, Limits, ModelError, ModelRequest, ModelResponse, NativeModelClient, StopKind,
};
use engine::worker::{Loop, Models, Settings, Stores as LoopStores};
use parking_lot::Mutex;
use serde_json::{Value, json};
use sessions::events::ModelUsage;
use sessions::signals::{LocalSignals, Signals};
use sessions::store::{NativeSessionReplace, NativeSessionsStore, SessionFilter, SessionsStore, StoreError};
use sessions::types::{Session, SessionId};
use shared::Pagination;
use shared::{BackendError, WorkspaceId};

/// One scripted answer.
enum Say {
    Text(&'static str),
    Tool(&'static str, Value),
    /// Several tool calls in one reply.
    Calls(Vec<(&'static str, Value)>),
    /// Pend until the call is cancelled.
    Hold,
    /// End the turn with no content at all.
    Empty,
    /// Stop at the output cap after this text, and a call it cut off when given.
    Cut(&'static str, Option<&'static str>),
    /// Fill the context window after unsigned thinking and this text, and a call it cut off.
    Full(&'static str),
    Fail(ModelError),
}

/// Plays its script in order, then says "done"; records each request. An
/// agent with a script of its own (`per_agent`) plays that one, so threads
/// that call the model at the same time each get their own lines. A
/// compaction request is answered from `summaries` (a summary by default, or
/// none) and takes no turn of the script.
#[derive(Default)]
struct Scripted {
    script: Mutex<VecDeque<Say>>,
    agents: Mutex<std::collections::HashMap<String, VecDeque<Say>>>,
    asked: Mutex<Vec<ModelRequest>>,
    window: Mutex<u64>,
    /// The most output tokens the model list gives; `None`, it gives none.
    max_output: Mutex<Option<u32>>,
    /// Whether each read of the limits fails, in order; one past the last does not.
    unread: Mutex<VecDeque<bool>>,
    summaries: Mutex<VecDeque<Option<&'static str>>>,
    /// The input tokens each turn reports.
    input: Mutex<u64>,
    /// The provider refuses to write a compaction itself.
    refuses_compaction: bool,
    /// When set, that refusal waits for it.
    refusal: Option<tokio::sync::Notify>,
}

impl Scripted {
    fn new(script: Vec<Say>) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into()),
            window: Mutex::new(200_000),
            input: Mutex::new(10),
            ..Self::default()
        })
    }

    /// Each agent, by name, plays its own script.
    fn per_agent(scripts: Vec<(String, Vec<Say>)>) -> Arc<Self> {
        let model = Self::new(Vec::new());
        *model.agents.lock() = scripts.into_iter().map(|(name, script)| (name, script.into())).collect();
        model
    }
}

impl NativeModelClient for Scripted {
    async fn complete(&self, req: ModelRequest) -> Result<ModelResponse, ModelError> {
        let compacting = req.compact.as_ref().map(|c| c.mode);
        let agent = req.agent.clone();
        self.asked.lock().push(req);
        if let Some(mode) = compacting {
            let usage = ModelUsage { input_tokens: 50, output_tokens: 5, ..ModelUsage::default() };
            let refuses = mode == CompactionMode::Provider && self.refuses_compaction;
            if let Some(refusal) = self.refusal.as_ref().filter(|_| refuses) {
                refusal.notified().await;
            }
            if refuses {
                let refused = "400: {\"error\":{\"type\":\"invalid_request_error\"}}";
                return Err(ModelError::fatal("400", refused));
            }
            let content = match self.summaries.lock().pop_front().unwrap_or(Some("the summary")) {
                Some(s) if mode == CompactionMode::Handoff => vec![Block::text(s)],
                Some(s) => vec![Block::Compaction { content: s.into(), signature: "sig".into() }],
                None => Vec::new(),
            };
            let stop = match content.first() {
                Some(Block::Compaction { .. }) => StopKind::Compaction,
                _ => StopKind::EndTurn,
            };
            return Ok(ModelResponse { content, stop, usage, cost: Some(0.001), ..ModelResponse::default() });
        }
        let own = self.agents.lock().get_mut(&agent).and_then(VecDeque::pop_front);
        let say = own.or_else(|| self.script.lock().pop_front()).unwrap_or(Say::Text("done"));
        let usage =
            ModelUsage { input_tokens: *self.input.lock(), output_tokens: 2, ..ModelUsage::default() };
        let (content, stop) = match say {
            Say::Text(t) => (vec![Block::text(t)], StopKind::EndTurn),
            Say::Tool(name, input) => {
                (vec![Block::ToolUse { id: "toolu_1".into(), name: name.into(), input }], StopKind::ToolUse)
            }
            Say::Calls(calls) => {
                let blocks = calls
                    .into_iter()
                    .enumerate()
                    .map(|(i, (name, input))| Block::ToolUse {
                        id: format!("toolu_{i}"),
                        name: name.into(),
                        input,
                    })
                    .collect();
                (blocks, StopKind::ToolUse)
            }
            Say::Hold => return std::future::pending().await,
            Say::Empty => (Vec::new(), StopKind::EndTurn),
            Say::Cut(text, call) => {
                let mut blocks = vec![
                    Block::Thinking { thinking: String::new(), signature: "sig".into() },
                    Block::text(text),
                ];
                let cut = call.map(|name| Block::ToolUse {
                    id: "toolu_1".into(),
                    name: name.into(),
                    input: json!({}),
                });
                blocks.extend(cut);
                (blocks, StopKind::MaxTokens)
            }
            Say::Full(text) => {
                let call =
                    Block::ToolUse { id: "toolu_1".into(), name: "bash".into(), input: json!({"comm": ""}) };
                let thinking = Block::Thinking { thinking: "hm".into(), signature: String::new() };
                (vec![thinking, Block::text(text), call], StopKind::ContextFull)
            }
            Say::Fail(e) => return Err(e),
        };
        let thought = content.iter().any(|b| matches!(b, Block::Thinking { .. }));
        let cost = Some(0.004);
        Ok(ModelResponse { content, stop, usage, thought, cost, ..ModelResponse::default() })
    }

    async fn limits(&self, _: &str, _: Duration) -> Result<Limits, ModelError> {
        if self.unread.lock().pop_front().unwrap_or(false) {
            return Err(ModelError::retryable("503", "503: the list is down"));
        }
        Ok(Limits { window: *self.window.lock(), max_output: *self.max_output.lock() })
    }
}

/// The queue is shared, so these tests take turns, each with its own worker.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A test's loop worker; it stops when the test ends, passed or not.
struct Worker {
    task: tokio::task::JoinHandle<()>,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The step queue's row for a session.
#[derive(diesel::QueryableByName)]
struct Step {
    #[diesel(sql_type = diesel::sql_types::Bool)]
    leased: bool,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    due_in: i64,
}

async fn db() -> store_postgres::PgBackend {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
    store_postgres::PgBackend::connect(&url).await.unwrap()
}

/// `session`'s step, if one is queued: whether it is leased, and the seconds
/// until it is due.
async fn step_of(session: &str) -> Option<Step> {
    let pg = db().await;
    let mut conn = pg.diesel.get().await.unwrap();
    let q = diesel::sql_query(
        "SELECT lease_until IS NOT NULL AS leased, \
         extract(epoch FROM due_at - now())::bigint AS due_in FROM loop_steps WHERE session_id = $1",
    )
    .bind::<diesel::sql_types::Text, _>(session);
    let rows: Vec<Step> = diesel_async::RunQueryDsl::load(q, &mut *conn).await.unwrap();
    rows.into_iter().next()
}

/// A budget that admits nothing: it defers each step, or cannot be read.
struct Closed(Option<i64>);

impl NativeModelBudget for Closed {
    async fn admit(&self, _: &str) -> Result<Admit, BackendError> {
        self.0.map(Admit::Later).ok_or_else(|| BackendError::new(std::io::Error::other("valkey down")))
    }

    async fn spend(&self, _: &str, _: u64) -> Result<(), BackendError> {
        Ok(())
    }
}

/// A replica of the rig's app and a loop worker calling `model`, sharing one
/// set of signals. Steps other tests left behind are cleared first.
async fn on_loop(rig: &Rig, model: Arc<Scripted>) -> (Router, Worker) {
    worker(rig, model, Tune::default()).await
}

/// How a test's worker differs from the default.
struct Tune {
    /// The share of the memory limit it claims steps below.
    memory_target: f64,
    budget: Arc<dyn ModelBudget>,
    /// The session rows it reads, when not the rig's.
    sessions: Option<Arc<dyn SessionsStore>>,
    /// Where its MCP client may connect.
    guard: shared::net::Guard,
    /// Its compaction settings.
    compaction: engine::turn::compact::Compaction,
    /// How long its MCP requests may take, when not the loop's.
    mcp_timeout: Option<Duration>,
    /// Its claims' lease.
    lease: Duration,
    /// The step queue it claims from, when not the rig's.
    queue: Option<Arc<dyn sessions::steps::Steps>>,
    /// `AGENTD_MAX_OUTPUT_TOKENS`.
    max_tokens: Option<u32>,
    /// `AGENTD_MAX_CONTINUATIONS`.
    continuations: u32,
}

impl Default for Tune {
    fn default() -> Self {
        Self {
            memory_target: f64::INFINITY,
            budget: Arc::new(Unlimited),
            sessions: None,
            guard: shared::net::Guard::default(),
            compaction: engine::turn::compact::Compaction::default(),
            mcp_timeout: None,
            lease: Duration::from_secs(60),
            queue: None,
            max_tokens: Some(1000),
            continuations: 8,
        }
    }
}

/// Session rows whose reads fail, as with the database down.
struct Unreadable(Arc<dyn SessionsStore>);

impl NativeSessionReplace for Unreadable {
    async fn replace(
        &self,
        ws: &WorkspaceId,
        read: &Session,
        s: Session,
        deliveries: &[webhooks::Delivery],
    ) -> Result<(), StoreError> {
        self.0.replace(ws, read, s, deliveries).await
    }
}

impl NativeSessionsStore for Unreadable {
    async fn insert(
        &self,
        ws: &WorkspaceId,
        s: Session,
        initial: &[sessions::Event],
    ) -> Result<(), StoreError> {
        self.0.insert(ws, s, initial).await
    }

    async fn get(&self, _: &WorkspaceId, _: &SessionId) -> Result<Session, StoreError> {
        Err(StoreError::Backend(BackendError::new(std::io::Error::other("database down"))))
    }

    async fn delete(&self, ws: &WorkspaceId, id: &SessionId) -> Result<Session, StoreError> {
        self.0.delete(ws, id).await
    }

    async fn list(
        &self,
        ws: &WorkspaceId,
        filter: &SessionFilter,
        page: &Pagination,
    ) -> Result<Vec<Session>, StoreError> {
        self.0.list(ws, filter, page).await
    }
}

/// `on_loop`, with a worker tuned by `tune`.
async fn worker(rig: &Rig, model: Arc<Scripted>, tune: Tune) -> (Router, Worker) {
    let Tune {
        memory_target,
        budget,
        sessions,
        guard,
        compaction,
        mcp_timeout,
        lease,
        queue,
        max_tokens,
        continuations,
    } = tune;
    let turn = SERIAL.lock().await;
    LazyLock::force(&context_full::METRICS);
    let pg = db().await;
    let mut conn = pg.diesel.get().await.unwrap();
    // Earlier runs' steps, and the runtime queue's items other tests poll for.
    for leftover in ["DELETE FROM loop_steps", "DELETE FROM work_items WHERE queue = 'runtime'"] {
        diesel_async::RunQueryDsl::execute(diesel::sql_query(leftover), &mut *conn).await.unwrap();
    }
    let signals: Arc<dyn Signals> = Arc::new(LocalSignals::default());
    let app = rig.replica(&rig.stores, Streaming { signals: signals.clone(), ..Streaming::default() });
    let mut mcp = api::agent_loop::mcp(&rig.stores, guard);
    mcp.timeout = mcp_timeout.unwrap_or(mcp.timeout);
    let stores = LoopStores {
        steps: queue.unwrap_or_else(|| rig.stores.steps.clone()),
        sessions: sessions.unwrap_or_else(|| rig.stores.sessions.clone()),
        log: rig.stores.session_events.clone(),
        work: rig.work.clone(),
        files: Arc::new(files::FilesService::new(rig.stores.files.clone())),
        skills: Arc::new(skills::SkillsService::new(
            rig.stores.skills.clone(),
            rig.stores.skill_versions.clone(),
        )),
        mcp,
    };
    let retry = Retry { attempts: 3, first: Duration::from_millis(10), deadline: Duration::from_secs(20) };
    let models = Models {
        client: model,
        retry,
        budget,
        max_tokens,
        continuations,
        summarized_thinking: false,
        compaction,
    };
    let settings =
        Settings { owner: format!("test-{}", common::stamp()), lease, per_workspace: 1000, memory_target };
    (app, Worker { task: Loop::new(stores, models, signals, settings).spawn(), _turn: turn })
}

async fn session(app: &Router, env: &str, tools: Value) -> String {
    let agent =
        json!({"name": format!("loop-{}", common::stamp()), "model": "claude-haiku-5-5", "tools": tools});
    let (st, agent) = send_to(app, request("POST", "/v1/agents", Auth::Key(KEY), Some(agent))).await;
    assert_eq!(st, StatusCode::OK, "{agent}");
    let body = json!({"agent": agent["id"], "environment_id": env});
    let (st, s) = send_to(app, request("POST", "/v1/sessions", Auth::Key(KEY), Some(body))).await;
    assert_eq!(st, StatusCode::OK, "{s}");
    s["id"].as_str().unwrap().to_owned()
}

fn message(text: &str) -> Value {
    json!({"events": [{"type": "user.message", "content": [{"type": "text", "text": text}]}]})
}

async fn send(app: &Router, session: &str, body: Value) -> (StatusCode, Value) {
    send_to(app, request("POST", &format!("/v1/sessions/{session}/events"), Auth::Key(KEY), Some(body))).await
}

/// The session's events, once one of type `until` (or any of them) is there,
/// listed as the SDKs list them, with `beta=true`.
async fn events_until(app: &Router, session: &str, until: &str, count: usize) -> Vec<Value> {
    for _ in 0..200 {
        let uri = format!("/v1/sessions/{session}/events?beta=true&limit=1000");
        let (_, page) = send_to(app, request("GET", &uri, Auth::Key(KEY), None)).await;
        let events = page["data"].as_array().cloned().unwrap_or_default();
        if events.iter().filter(|e| e["type"] == until).count() >= count {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let uri = format!("/v1/sessions/{session}/events?beta=true&limit=1000");
    let (_, page) = send_to(app, request("GET", &uri, Auth::Key(KEY), None)).await;
    panic!("no {count} `{until}` in {session}'s log: {page}");
}

fn types(events: &[Value]) -> Vec<&str> {
    events.iter().map(|e| e["type"].as_str().unwrap_or_default()).collect()
}

const ALLOW: &str = "always_allow";

fn toolset(policy: &str) -> Value {
    json!([{"type": "agent_toolset_20260401", "default_config": {"permission_policy": {"type": policy}}}])
}

#[tokio::test]
async fn a_message_gets_one_answer_in_live_s_order() {
    // L-1, L-16, L-17, S-3, and live probe 1's order.
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("hi there")]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    let (st, _) = send(&app, &s, message("hello")).await;
    assert_eq!(st, StatusCode::OK);
    let events = events_until(&app, &s, "session.status_idle", 1).await;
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
    assert!(events[2]["processed_at"].is_string(), "the step took the message");
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let (_, got) = send_to(&app, request("GET", &format!("/v1/sessions/{s}"), Auth::Key(KEY), None)).await;
    assert_eq!((got["status"].as_str(), got["usage"]["input_tokens"].as_u64()), (Some("idle"), Some(10)));
    assert_eq!(
        got["usage"]["list_cost"],
        json!({"amount": "0", "currency": "USD"}),
        "0.4 cents, to the nearest cent"
    );
    let asked = model.asked.lock();
    assert_eq!(asked.len(), 1);
    assert!(matches!(&asked[0].messages[0].content[0], Block::Text { text } if text == "hello"));
}

#[tokio::test]
async fn a_self_hosted_built_in_call_idles_requires_action_and_its_result_continues_the_turn() {
    // L-2, L-3, L-8, L-13.
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Tool("bash", json!({"command": "ls"})), Say::Text("listed")]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("self_hosted").await;
    let s = session(&app, &env, toolset(ALLOW)).await;
    send(&app, &s, message("list files")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let call = events.iter().find(|e| e["type"] == "agent.tool_use").unwrap().clone();
    assert_eq!(call["evaluated_permission"], "allow");
    assert_eq!(call["evaluation"], json!({"type": "always_allow"}));
    // Live's poll replay, 2026-11-11: the call, then the reply's end.
    let tail: Vec<&str> = types(&events).into_iter().rev().take(5).collect();
    assert_eq!(
        tail,
        [
            "session.status_idle",
            "session.usage",
            "session.thread_status_idle",
            "span.model_request_end",
            "agent.tool_use"
        ]
    );
    let end = events.iter().find(|e| e["type"] == "span.model_request_end").unwrap();
    assert_eq!(end["model_usage"]["speed"], "standard");
    let idle = events.last().unwrap();
    assert_eq!(idle["stop_reason"], json!({"type": "requires_action", "event_ids": [call["id"]]}));
    let (_, item) = rig.call("GET", &format!("/v1/environments/{env}/work/{s}"), Auth::Key(KEY), None).await;
    assert_eq!(
        (item["state"].as_str(), item["environment_id"].as_str()),
        (Some("queued"), Some(env.as_str()))
    );

    let result = json!({"events": [{"type": "user.tool_result", "tool_use_id": call["id"], "content": [{"type": "text", "text": "a.txt"}]}]});
    let (st, body) = send_to(
        &app,
        request("POST", &format!("/v1/sessions/{s}/events"), Auth::Bearer(&rig.token(&s)), Some(result)),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(&app, &s, "session.status_idle", 2).await;
    let at = types(&events).iter().position(|t| *t == "user.tool_result").unwrap();
    assert_eq!(
        types(&events)[at - 1..=at + 3],
        [
            "session.status_idle",
            "user.tool_result",
            "session.status_running",
            "session.thread_status_running",
            "span.model_request_start"
        ],
        "live stamps the worker's result on arrival"
    );
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    assert!(model.asked.lock()[1].messages.iter().any(|m| {
        m.content.iter().any(|b| matches!(b, Block::ToolResult { content, .. } if content == "a.txt"))
    }));
}

#[tokio::test]
async fn a_cloud_session_stays_running_while_its_worker_runs_a_built_in_call() {
    // L-4, L-8: the runtime queue, and the worker's result shown as the agent's.
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Tool("bash", json!({"command": "ls"})), Say::Text("listed")]);
    let (app, _worker) = on_loop(&rig, model).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, toolset(ALLOW)).await;
    send(&app, &s, message("list files")).await;
    let events = events_until(&app, &s, "agent.tool_use", 1).await;
    let call = events.iter().find(|e| e["type"] == "agent.tool_use").unwrap().clone();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (_, got) = send_to(&app, request("GET", &format!("/v1/sessions/{s}"), Auth::Key(KEY), None)).await;
    assert_eq!(got["status"], "running");
    let (_, item) = rig.call("GET", &format!("/v1/environments/{env}/work/{s}"), Auth::Key(KEY), None).await;
    assert_eq!(item["state"], "queued", "on the runtime queue: {item}");
    let result = json!({"events": [{"type": "user.tool_result", "tool_use_id": call["id"], "content": [{"type": "text", "text": "a.txt"}]}]});
    send_to(
        &app,
        request("POST", &format!("/v1/sessions/{s}/events"), Auth::Bearer(&rig.token(&s)), Some(result)),
    )
    .await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let mirrored = events.iter().find(|e| e["type"] == "agent.tool_result").unwrap();
    assert_eq!(
        (mirrored["tool_use_id"].clone(), mirrored["content"][0]["text"].clone()),
        (call["id"].clone(), json!("a.txt"))
    );
}

#[tokio::test]
async fn asked_and_custom_tools_wait_for_the_client() {
    // L-13, L-14: a confirmation allows or denies; a custom result continues.
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![
        Say::Tool("bash", json!({"command": "rm x"})),
        Say::Text("ok"),
        Say::Tool("lookup", json!({"k": 1})),
        Say::Text("found"),
    ]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("self_hosted").await;
    let tools = json!([
        {"type": "agent_toolset_20260401", "default_config": {"permission_policy": {"type": "always_ask"}}},
        {"type": "custom", "name": "lookup", "description": "Look a value up.", "input_schema": {"type": "object"}}
    ]);
    let s = session(&app, &env, tools).await;
    send(&app, &s, message("clean up")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let ask = events.iter().find(|e| e["type"] == "agent.tool_use").unwrap().clone();
    assert_eq!(ask["evaluated_permission"], "ask");
    assert_eq!(ask["evaluation"], json!({"type": "always_ask"}));
    let deny = json!({"events": [{"type": "user.tool_confirmation", "tool_use_id": ask["id"], "result": "deny", "deny_message": "not that"}]});
    let (st, body) = send(&app, &s, deny).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(&app, &s, "session.status_idle", 2).await;
    let refused = events.iter().find(|e| e["type"] == "agent.tool_result").unwrap();
    assert_eq!(
        (refused["is_error"].clone(), refused["content"][0]["text"].clone()),
        (json!(true), json!("not that"))
    );

    let (st, body) = send(&app, &s, message("look it up")).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(&app, &s, "session.status_idle", 3).await;
    let custom = events.iter().find(|e| e["type"] == "agent.custom_tool_use").unwrap().clone();
    assert_eq!(
        events.last().unwrap()["stop_reason"],
        json!({"type": "requires_action", "event_ids": [custom["id"]]})
    );
    let answer = json!({"events": [{"type": "user.custom_tool_result", "custom_tool_use_id": custom["id"], "content": [{"type": "text", "text": "42"}]}]});
    send(&app, &s, answer).await;
    let events = events_until(&app, &s, "session.status_idle", 4).await;
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
}

#[tokio::test]
async fn an_interrupt_during_the_call_cancels_it_and_idles_the_session() {
    // L-6, P6 (live probe 3).
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Hold]);
    let (app, _worker) = on_loop(&rig, model).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("write a long story")).await;
    events_until(&app, &s, "span.model_request_start", 1).await;
    send(&app, &s, json!({"events": [{"type": "user.interrupt"}]})).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let end = events.iter().find(|e| e["type"] == "span.model_request_end").unwrap();
    assert_eq!(end["is_error"], true);
    assert!(!types(&events).contains(&"agent.message"));
    let interrupt = events.iter().find(|e| e["type"] == "user.interrupt").unwrap();
    assert!(interrupt["processed_at"].is_string());
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let after = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(types(&after), types(&events), "nothing runs after the interrupt");
}

#[tokio::test]
async fn a_failing_model_is_retried_then_the_turn_stops_with_retries_exhausted() {
    // M-2.
    let Some(rig) = Rig::new().await else { return };
    let busy = || Say::Fail(ModelError::retryable("529", "529").wait(Some(Duration::from_millis(20))));
    let model = Scripted::new(vec![busy(), busy(), busy()]);
    let (lines, _guard) = test_support::LogLines::capture();
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hi")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(model.asked.lock().len(), 3, "all three attempts");
    assert!(types(&events).contains(&"session.error"));
    let mut ended = lines.holding("loop: the turn ended on a model error");
    ended.retain(|line| line["session"] == s.as_str());
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!([&ended[0]["level"], &ended[0]["code"]], ["WARN", "529"]);
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "retries_exhausted"}));
}

#[tokio::test]
async fn a_turn_a_fatal_error_ends_is_one_info_line() {
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Fail(ModelError::fatal("400", "400: bad"))]);
    let (lines, _guard) = test_support::LogLines::capture();
    let (app, _worker) = on_loop(&rig, model).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hi")).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    let mut ended = lines.holding("loop: the turn ended on a model error");
    ended.retain(|line| line["session"] == s.as_str());
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert_eq!([&ended[0]["level"], &ended[0]["code"]], ["INFO", "400"]);
}

#[tokio::test]
async fn a_spent_budget_stops_the_turn_before_the_next_call() {
    // L-18. Each call costs 0.4 cents: the exact cost passes the 1 cent budget on the third.
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("one"), Say::Text("two"), Say::Text("three")]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let env = rig.environment("cloud").await;
    let agent = json!({"name": format!("loop-{}", common::stamp()), "model": "claude-haiku-5-5"});
    let (_, agent) = send_to(&app, request("POST", "/v1/agents", Auth::Key(KEY), Some(agent))).await;
    let body = json!({"agent": agent["id"], "environment_id": env, "budget": {"type": "limit", "max_list_cost": {"amount": "1", "currency": "USD"}}});
    let (_, created) = send_to(&app, request("POST", "/v1/sessions", Auth::Key(KEY), Some(body))).await;
    let s = created["id"].as_str().unwrap().to_owned();
    for (n, text) in ["one", "two", "three", "four"].into_iter().enumerate() {
        send(&app, &s, message(text)).await;
        events_until(&app, &s, "session.status_idle", n + 1).await;
    }
    let events = events_until(&app, &s, "session.status_idle", 4).await;
    let stops: Vec<&Value> = events
        .iter()
        .filter(|e| e["type"] == "session.status_idle")
        .map(|e| &e["stop_reason"]["type"])
        .collect();
    assert_eq!(stops, ["end_turn", "end_turn", "end_turn", "budget_reached"]);
    assert_eq!(model.asked.lock().len(), 3, "no call once the exact cost reaches the budget");
    let (_, got) = send_to(&app, request("GET", &format!("/v1/sessions/{s}"), Auth::Key(KEY), None)).await;
    assert_eq!(
        got["usage"]["list_cost"],
        json!({"amount": "1", "currency": "USD"}),
        "1.2 cents, to the nearest cent"
    );
}

#[tokio::test]
async fn a_coordinator_delegates_to_a_roster_thread_and_hears_back() {
    // L-15.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    let name = format!("helper-{}", common::stamp());
    let coordinator = format!("coord-{}", common::stamp());
    // The coordinator and its helper call the model at the same time, each
    // playing its own script.
    let model = Scripted::per_agent(vec![
        (
            coordinator.clone(),
            vec![
                Say::Tool("create_agent", json!({"agent_name": name, "task": "do it"})),
                Say::Text("waiting"),
                Say::Text("all done"),
            ],
        ),
        (name.clone(), vec![Say::Text("done by the helper")]),
    ]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let helper = json!({"name": name, "model": "claude-haiku-5-5"});
    let (_, helper) = send_to(&app, request("POST", "/v1/agents", Auth::Key(KEY), Some(helper))).await;
    let coord = json!({
        "name": coordinator, "model": "claude-haiku-5-5",
        "multiagent": {"type": "coordinator", "agents": [{"type": "agent", "id": helper["id"], "version": helper["version"]}]},
    });
    let (st, coord) = send_to(&app, request("POST", "/v1/agents", Auth::Key(KEY), Some(coord))).await;
    assert_eq!(st, StatusCode::OK, "{coord}");
    let (_, person) =
        send_to(&app, request("POST", "/v1/user_profiles", Auth::Key(KEY), Some(json!({})))).await;
    let person = person["id"].as_str().unwrap();
    let body = json!({"agent": coord["id"], "environment_id": env, "metadata": {"user_id": "ada"}});
    let mut create = request("POST", "/v1/sessions", Auth::Key(KEY), Some(body));
    create.headers_mut().insert("anthropic-user-profile-id", person.parse().unwrap());
    let (_, created) = send_to(&app, create).await;
    let s = created["id"].as_str().unwrap().to_owned();
    send(&app, &s, message("run it")).await;
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let t = types(&events);
    for kind in ["session.thread_created", "agent.thread_message_sent", "agent.thread_message_received"] {
        assert!(t.contains(&kind), "{kind} in {t:?}");
    }
    assert_eq!(
        t.iter().filter(|k| **k == "session.status_idle").count(),
        1,
        "the session idles once, at the end: {t:?}"
    );
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let thread =
        events.iter().find(|e| e["type"] == "session.thread_created").unwrap()["session_thread_id"].clone();
    let uri = format!("/v1/sessions/{s}/threads/{}/events", thread.as_str().unwrap());
    let (st, page) = send_to(&app, request("GET", &uri, Auth::Key(KEY), None)).await;
    assert_eq!(st, StatusCode::OK, "{page}");
    let on_thread = page["data"].as_array().unwrap();
    assert!(
        on_thread
            .iter()
            .any(|e| e["type"] == "agent.message" && e["content"][0]["text"] == "done by the helper"),
        "the helper's events are on its thread: {page}"
    );
    let asked = model.asked.lock();
    assert!(asked.iter().any(|r| r.agent == name), "the helper calls the model");
    let heard = asked.iter().filter(|r| r.agent == coordinator).any(|r| {
        r.messages.iter().flat_map(|m| &m.content).any(|b| matches!(b, Block::Text { text } if text.starts_with("<agent-notification thread_id=") && text.contains(&format!("agent_name=\"{name}\""))))
    });
    assert!(heard, "the coordinator hears the helper's reply");
    assert!(asked.iter().all(|r| r.end_user == person), "both agents call for the session's person");
}

#[tokio::test]
async fn an_outcome_is_graded_on_its_own_thread_until_satisfied() {
    // L-5.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    let verdict = |result: &str| {
        let met = result == "satisfied";
        let grade = json!({"result": result, "criteria": [{"criterion": "tone", "met": met, "finding": "too short"}]});
        Say::Text(Box::leak(grade.to_string().into_boxed_str()))
    };
    let model = Scripted::new(vec![
        Say::Text("draft"),
        verdict("needs_revision"),
        Say::Text("revised"),
        verdict("satisfied"),
        Say::Text("summary"),
    ]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let s = session(&app, &env, json!([])).await;
    let outcome = json!({"events": [{"type": "user.define_outcome", "description": "Write a poem.", "rubric": {"type": "text", "content": "### Tone\nWarm."}, "max_iterations": 3}]});
    let (st, body) = send(&app, &s, outcome).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let t = types(&events);
    assert_eq!(t.iter().filter(|k| **k == "span.outcome_evaluation_start").count(), 2, "{t:?}");
    assert!(t.contains(&"span.outcome_evaluation_ongoing"));
    let ends: Vec<&Value> = events.iter().filter(|e| e["type"] == "span.outcome_evaluation_end").collect();
    assert_eq!(
        (ends[0]["result"].as_str(), ends[1]["result"].as_str()),
        (Some("needs_revision"), Some("satisfied"))
    );
    assert_eq!(t.iter().filter(|k| **k == "session.status_idle").count(), 1, "graded without idling: {t:?}");
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let asked = model.asked.lock().clone();
    assert_eq!(asked.len(), 5);
    assert_eq!(asked[1].agent, "grader");
    assert!(asked[1].system.starts_with("You are an outcome grader"));
    assert!(
        asked[2]
            .messages
            .iter()
            .flat_map(|m| &m.content)
            .any(|b| matches!(b, Block::Text { text } if text.contains("too short"))),
        "the agent hears the findings"
    );
    let (_, got) = send_to(&app, request("GET", &format!("/v1/sessions/{s}"), Auth::Key(KEY), None)).await;
    assert_eq!(got["outcome_evaluations"][0]["result"], "satisfied");
}

#[tokio::test]
async fn an_interrupt_answers_a_waiting_built_in_call_with_live_s_text_and_a_second_stops_the_work() {
    // L-6, L-7.
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Tool("bash", json!({"command": "sleep 100"}))]);
    let (app, _worker) = on_loop(&rig, model).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, toolset(ALLOW)).await;
    send(&app, &s, message("wait")).await;
    let events = events_until(&app, &s, "agent.tool_use", 1).await;
    let call = events.iter().find(|e| e["type"] == "agent.tool_use").unwrap().clone();
    let twice = json!({"events": [{"type": "user.interrupt"}, {"type": "user.interrupt"}]});
    let (st, body) = send(&app, &s, twice).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let cut = events.iter().find(|e| e["type"] == "agent.tool_result").unwrap();
    assert_eq!(
        (cut["tool_use_id"].clone(), cut["is_error"].clone(), cut["content"][0]["text"].clone()),
        (
            call["id"].clone(),
            json!(true),
            json!("Tool execution was interrupted before completion. Please retry.")
        )
    );
    assert_eq!(events.last().unwrap()["stop_reason"], json!({"type": "end_turn"}));
    let (_, item) = rig.call("GET", &format!("/v1/environments/{env}/work/{s}"), Auth::Key(KEY), None).await;
    assert_eq!(item["state"], "stopped", "the second interrupt force-stopped the work: {item}");
}

#[tokio::test]
async fn a_worker_claims_steps_while_its_memory_is_under_the_target() {
    // S-8: no count caps a worker; at its memory target it holds one step.
    let Some(rig) = Rig::new().await else { return };
    for (target, held) in [(f64::INFINITY, 5), (0.0, 1)] {
        let model = Scripted::new((0..5).map(|_| Say::Hold).collect());
        let (app, worker) =
            worker(&rig, model.clone(), Tune { memory_target: target, ..Tune::default() }).await;
        let env = rig.environment("cloud").await;
        for _ in 0..5 {
            let s = session(&app, &env, json!([])).await;
            send(&app, &s, message("think for a while")).await;
        }
        for _ in 0..200 {
            if model.asked.lock().len() >= held {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(model.asked.lock().len(), held, "memory target {target}");
        drop(worker);
    }
}

#[tokio::test]
async fn a_step_over_the_model_budget_waits_without_calling_the_model() {
    // M-4: over the budget, the step is due again next minute; with the
    // budget unreadable, it goes back on the queue.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    for (budget, due) in [(Closed(Some(42)), 30..=42), (Closed(None), -1..=1)] {
        let model = Scripted::new(Vec::new());
        let (app, worker) =
            worker(&rig, model.clone(), Tune { budget: Arc::new(budget), ..Tune::default() }).await;
        let s = session(&app, &env, json!([])).await;
        send(&app, &s, message("hi")).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let step = step_of(&s).await.expect("the step stays queued");
        assert!(!step.leased && due.contains(&step.due_in), "due in {}s", step.due_in);
        assert!(model.asked.lock().is_empty(), "no model call");
        drop(worker);
    }
}

#[tokio::test]
async fn a_loop_replica_serves_no_route() {
    // R-1: only `api` and `all` replicas serve the API.
    let Some(rig) = Rig::new().await else { return };
    let app = rig.replica(&rig.stores, Streaming { role: Role::Loop, ..Streaming::default() });
    let (st, _) = send_to(&app, request("GET", "/v1/agents", Auth::Key(KEY), None)).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send_to(&rig.app, request("GET", "/v1/agents", Auth::Key(KEY), None)).await;
    assert_eq!(st, StatusCode::OK);
}

#[tokio::test]
async fn a_step_that_cannot_read_its_session_goes_back_on_the_queue() {
    // Only a deleted session ends its step; a failed read retries it.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    let model = Scripted::new(Vec::new());
    let tune = Tune { sessions: Some(Arc::new(Unreadable(rig.stores.sessions.clone()))), ..Tune::default() };
    let (app, _worker) = worker(&rig, model.clone(), tune).await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hi")).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let step = step_of(&s).await.expect("the step stays queued");
    assert!(!step.leased && (3..=5).contains(&step.due_in), "due in {}s", step.due_in);
    assert!(model.asked.lock().is_empty());
}

#[tokio::test]
async fn a_file_rubric_reaches_the_grader_and_a_grader_with_no_verdict_fails_the_round() {
    // L-5: the rubric file's text is graded against; a grader that ends three
    // turns without a grade, with other text or with nothing, fails the round.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    let (st, file) = rig.upload(Auth::Key(KEY), "rubric.md", "### Tone\nWarm and specific.", None).await;
    assert_eq!(st, StatusCode::OK, "{file}");
    let model = Scripted::new(vec![
        Say::Text("draft"),
        Say::Text("hmm"),
        Say::Empty,
        Say::Empty,
        Say::Text("summary"),
    ]);
    let (app, _worker) = on_loop(&rig, model.clone()).await;
    let s = session(&app, &env, json!([])).await;
    let outcome = json!({"events": [{"type": "user.define_outcome", "description": "Write a poem.", "rubric": {"type": "file", "file_id": file["id"]}}]});
    let (st, body) = send(&app, &s, outcome).await;
    assert_eq!(st, StatusCode::OK, "{body}");
    let events = events_until(&app, &s, "session.status_idle", 1).await;
    let end = events.iter().find(|e| e["type"] == "span.outcome_evaluation_end").unwrap();
    assert_eq!(end["result"], "failed", "{end}");
    let asked = model.asked.lock().clone();
    assert_eq!(asked.len(), 5, "three grader turns, then one more primary turn");
    let rubric = |r: &ModelRequest| {
        r.messages
            .iter()
            .flat_map(|m| &m.content)
            .any(|b| matches!(b, Block::Text { text } if text.contains("Warm and specific.")))
    };
    assert!(rubric(&asked[0]), "the agent reads the rubric");
    assert!(rubric(&asked[1]), "the grader reads the rubric");
}

/// One enabled endpoint for the rig's organization, so its commits and vault writes queue deliveries.
async fn hooks(rig: &Rig) {
    let pg = db().await;
    let mut conn = pg.diesel.get().await.unwrap();
    let q = diesel::sql_query(
        "INSERT INTO webhook_endpoints (endpoint_id, org_id, url) VALUES ('whep_' || $1, $1, 'https://hooks.agentd.test/in') \
         ON CONFLICT DO NOTHING",
    )
    .bind::<diesel::sql_types::Text, _>(&rig.org);
    diesel_async::RunQueryDsl::execute(q, &mut *conn).await.unwrap();
}

/// The `data.type` of each delivery about `id`, oldest first.
async fn webhooks_about(id: &str) -> Vec<String> {
    #[derive(diesel::QueryableByName)]
    struct Row {
        #[diesel(sql_type = diesel::sql_types::Text)]
        kind: String,
    }
    let pg = db().await;
    let mut conn = pg.diesel.get().await.unwrap();
    let q = diesel::sql_query(
        "SELECT body::jsonb->'data'->>'type' AS kind FROM webhook_deliveries \
         WHERE body::jsonb->'data'->>'id' = $1 ORDER BY next_attempt_at, webhook_id",
    )
    .bind::<diesel::sql_types::Text, _>(id);
    let rows: Vec<Row> = diesel_async::RunQueryDsl::load(q, &mut *conn).await.unwrap();
    rows.into_iter().map(|r| r.kind).collect()
}

#[tokio::test]
async fn each_status_change_of_a_turn_sends_its_webhook_in_its_commit() {
    // H-1: running, then idle; an interrupt of an idle session sends none.
    let Some(rig) = Rig::new().await else { return };
    let model = Scripted::new(vec![Say::Text("hi")]);
    hooks(&rig).await;
    let (app, _worker) = worker(&rig, model, Tune::default()).await;
    let env = rig.environment("cloud").await;
    let s = session(&app, &env, json!([])).await;
    send(&app, &s, message("hello")).await;
    events_until(&app, &s, "session.status_idle", 1).await;
    assert_eq!(webhooks_about(&s).await, ["session.status_run_started", "session.status_idled"]);
    send(&app, &s, json!({"events": [{"type": "user.interrupt"}]})).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(webhooks_about(&s).await.len(), 2, "no status change, no webhook");
}
