//! Session streams across replicas: two apps over one database whose live
//! streams are on Valkey (`AGENTD_VALKEY_URL`), fed as the change feed feeds
//! them; the overload gate; the read replica; and the session delete. Gated
//! by `AGENTD_PG_TESTS=1` and `AGENTD_AWS_ENDPOINT`; the Valkey tests also
//! need `AGENTD_VALKEY_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use common::{Auth, KEY, Rig, Streaming, request, send_to};
use diesel::connection::{Instrumentation, InstrumentationEvent};
use http_body_util::BodyExt;
use parking_lot::Mutex;
use serde_json::{Value, json};
use sessions::events::EventId;
use sessions::live::{LiveStreams, LocalLive};
use sessions::live_feed::{LiveEnds, LiveEvents};
use sessions::store::DatabaseLoad;
use sessions::{Session, SessionId};
use shared::WorkspaceId;
use shared::ports::changes::{Change, ChangeOp, NativeChangeHandler};
use signals_valkey::ValkeyLive;
use store_postgres::{PgBackend, PgObserver, PoolSettings};
use tower::ServiceExt;

/// An open SSE response, read frame by frame.
struct Sse {
    body: Body,
    buffered: String,
}

impl Sse {
    async fn open(app: &Router, session: &str) -> Self {
        let req = request("GET", &format!("/v1/sessions/{session}/events/stream"), Auth::Key(KEY), None);
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        Self { body: resp.into_body(), buffered: String::new() }
    }

    /// The next event within `wait`: `Some(None)` once the stream ends,
    /// `None` when nothing came.
    async fn next(&mut self, wait: Duration) -> Option<Option<Value>> {
        let deadline = tokio::time::Instant::now() + wait;
        loop {
            if let Some(end) = self.buffered.find("\n\n") {
                let frame: String = self.buffered.drain(..end + 2).collect();
                let data = frame.lines().find_map(|l| l.strip_prefix("data: "));
                if let Some(data) = data {
                    return Some(Some(serde_json::from_str(data).unwrap()));
                }
                continue;
            }
            let frame = tokio::time::timeout_at(deadline, self.body.frame()).await.ok()?;
            let Some(frame) = frame else { return Some(None) };
            if let Ok(bytes) = frame.unwrap().into_data() {
                self.buffered.push_str(&String::from_utf8_lossy(&bytes));
            }
        }
    }

    async fn event(&mut self, wait: Duration) -> Value {
        self.next(wait).await.expect("an event in time").expect("the stream still open")
    }
}

fn live_on_valkey() -> Option<Arc<dyn LiveStreams>> {
    let url = std::env::var("AGENTD_VALKEY_URL").ok()?;
    let valkey = signals_valkey::Valkey::open(&url, false).unwrap();
    Some(Arc::new(ValkeyLive::connect(&valkey).unwrap()))
}

fn streaming(live: &Arc<dyn LiveStreams>) -> Streaming {
    Streaming { live: live.clone(), ..Streaming::default() }
}

fn message(text: &str) -> Value {
    json!({"events": [{"type": "user.message", "content": [{"type": "text", "text": text}]}]})
}

fn ids(rig: &Rig, session: &str) -> (WorkspaceId, SessionId) {
    (WorkspaceId::new(&rig.ws), SessionId::parse(session).unwrap())
}

/// A row as Debezium sends it: its key columns, and `doc` as JSON text.
fn row(ws: &WorkspaceId, id: &SessionId, doc: &impl serde::Serialize) -> Value {
    json!({"workspace_id": ws.as_str(), "session_id": id.as_str(), "doc": serde_json::to_string(doc).unwrap()})
}

fn change(table: &str, op: ChangeOp, before: Option<Value>, after: Option<Value>) -> Change {
    Change { table: table.into(), op, position: None, before, after }
}

/// The session's queued client events.
async fn queued(rig: &Rig, session: &str) -> Vec<EventId> {
    let (ws, id) = ids(rig, session);
    let log = &rig.stores.session_events;
    log.unprocessed_events(&ws, &id).await.unwrap().into_iter().map(|e| e.id).collect()
}

/// The change feed over the session's `session_events` rows of `events`,
/// each as Debezium sends an insert or a stamp: it appends the processed ones to `live`.
async fn feed(live: &Arc<dyn LiveStreams>, rig: &Rig, session: &str, events: &[EventId]) {
    let (ws, id) = ids(rig, session);
    let handler = LiveEvents(live.clone());
    let rows = rig.stores.session_events.events(&ws, &id).await.unwrap();
    for event in rows.iter().filter(|e| events.contains(&e.id)) {
        let insert = change("session_events", ChangeOp::Insert, None, Some(row(&ws, &id, event)));
        handler.handle(&insert).await.unwrap();
    }
}

/// A step takes the session's queued client events: they are stamped
/// processed, and the feed carries them to `live`.
async fn take(live: &Arc<dyn LiveStreams>, rig: &Rig, session: &str) {
    let (ws, id) = ids(rig, session);
    let taken = queued(rig, session).await;
    rig.stores.session_events.update_processed_at(&ws, &id, &taken, shared::Timestamp::now()).await.unwrap();
    feed(live, rig, session, &taken).await;
}

/// The change feed over the session's archive.
async fn feed_archive(live: &Arc<dyn LiveStreams>, rig: &Rig, session: &str) {
    let (ws, id) = ids(rig, session);
    let archived = rig.stores.sessions.get(&ws, &id).await.unwrap();
    assert!(archived.archived_at.is_some());
    let before = Session { archived_at: None, ..archived.clone() };
    let update =
        change("sessions", ChangeOp::Update, Some(row(&ws, &id, &before)), Some(row(&ws, &id, &archived)));
    LiveEnds(live.clone()).handle(&update).await.unwrap();
}

/// The change feed over the session's delete.
async fn feed_delete(live: &Arc<dyn LiveStreams>, rig: &Rig, session: &str) {
    let (ws, id) = ids(rig, session);
    let before = json!({"workspace_id": ws.as_str(), "session_id": id.as_str()});
    LiveEnds(live.clone()).handle(&change("sessions", ChangeOp::Delete, Some(before), None)).await.unwrap();
}

/// `event` as it was sent: processed, with its `processed_at` taken off.
fn as_sent(mut event: Value) -> Value {
    assert!(event["processed_at"].is_string(), "{event}");
    event.as_object_mut().unwrap().remove("processed_at");
    event
}

/// Within the live stream's reach.
const PUSHED: Duration = Duration::from_secs(3);

#[tokio::test]
async fn an_event_processed_through_one_replica_reaches_another_s_stream_in_order() {
    // LS-1, LS-4, over Valkey.
    let Some(rig) = Rig::new().await else { return };
    let (Some(feed_live), Some(a), Some(b)) = (live_on_valkey(), live_on_valkey(), live_on_valkey()) else {
        return;
    };
    let (a, b) = (rig.replica(&rig.stores, streaming(&a)), rig.replica(&rig.stores, streaming(&b)));
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let mut stream = Sse::open(&b, &session).await;
    let events = format!("/v1/sessions/{session}/events");
    let (st, first) = send_to(&a, request("POST", &events, Auth::Key(KEY), Some(message("one")))).await;
    assert_eq!(st, StatusCode::OK, "{first}");
    let (_, second) = send_to(&a, request("POST", &events, Auth::Key(KEY), Some(message("two")))).await;
    let sent = [first["data"][0].clone(), second["data"][0].clone()];
    feed(&feed_live, &rig, &session, &queued(&rig, &session).await).await;
    assert_eq!(stream.next(PUSHED).await, None, "live streams no queued copy");
    take(&feed_live, &rig, &session).await;
    for queued in &sent {
        assert_eq!(&as_sent(stream.event(PUSHED).await), queued, "the same event, processed, in order");
    }
    assert_eq!(stream.next(Duration::from_millis(500)).await, None, "each once");
}

#[tokio::test]
async fn a_stream_opened_while_an_event_is_queued_gets_it_once_processed() {
    // LS-1, LS-5: the stamp of an event sent before the stream opened still reaches it.
    let Some(rig) = Rig::new().await else { return };
    let (Some(feed_live), Some(a), Some(b)) = (live_on_valkey(), live_on_valkey(), live_on_valkey()) else {
        return;
    };
    let (a, b) = (rig.replica(&rig.stores, streaming(&a)), rig.replica(&rig.stores, streaming(&b)));
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let events = format!("/v1/sessions/{session}/events");
    let (_, sent) = send_to(&a, request("POST", &events, Auth::Key(KEY), Some(message("early")))).await;
    let mut stream = Sse::open(&b, &session).await;
    take(&feed_live, &rig, &session).await;
    assert_eq!(as_sent(stream.event(PUSHED).await), sent["data"][0]);
}

#[tokio::test]
async fn deleting_through_one_replica_ends_another_s_stream_with_session_deleted() {
    // LS-2, LS-9, over Valkey.
    let Some(rig) = Rig::new().await else { return };
    let (Some(feed_live), Some(a), Some(b)) = (live_on_valkey(), live_on_valkey(), live_on_valkey()) else {
        return;
    };
    let (a, b) = (rig.replica(&rig.stores, streaming(&a)), rig.replica(&rig.stores, streaming(&b)));
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let mut stream = Sse::open(&b, &session).await;
    let (st, _) =
        send_to(&a, request("DELETE", &format!("/v1/sessions/{session}"), Auth::Key(KEY), None)).await;
    assert_eq!(st, StatusCode::OK);
    feed_delete(&feed_live, &rig, &session).await;
    let last = stream.event(PUSHED).await;
    assert_eq!(
        (last["type"].as_str(), last["processed_at"].is_string()),
        (Some("session.deleted"), true),
        "{last}"
    );
    assert_eq!(stream.next(PUSHED).await, Some(None), "the stream ends after it");
}

#[tokio::test]
async fn archiving_through_one_replica_ends_another_s_stream_after_its_last_event() {
    // LS-2, LS-8, over Valkey.
    let Some(rig) = Rig::new().await else { return };
    let (Some(feed_live), Some(a), Some(b)) = (live_on_valkey(), live_on_valkey(), live_on_valkey()) else {
        return;
    };
    let (a, b) = (rig.replica(&rig.stores, streaming(&a)), rig.replica(&rig.stores, streaming(&b)));
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let mut stream = Sse::open(&b, &session).await;
    let archive = format!("/v1/sessions/{session}/archive");
    let (st, _) = send_to(&a, request("POST", &archive, Auth::Key(KEY), None)).await;
    assert_eq!(st, StatusCode::OK);
    // The archived end before the terminated event's entry: the end reads the log.
    feed_archive(&feed_live, &rig, &session).await;
    // The archive terminates the session (U3): its event, then the end.
    let last = stream.next(PUSHED).await.flatten().unwrap();
    assert_eq!(last["type"], "session.status_terminated");
    assert_eq!(stream.next(PUSHED).await, Some(None));
}

struct Switch(AtomicBool);

impl DatabaseLoad for Switch {
    fn overloaded(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

#[tokio::test]
async fn while_overloaded_a_new_stream_gets_529_and_an_open_one_keeps_streaming() {
    // F-5, with the gate forced.
    let Some(rig) = Rig::new().await else { return };
    let gate = Arc::new(Switch(AtomicBool::new(false)));
    let signals: Arc<dyn Signals> = Arc::new(LocalSignals::default());
    let app = rig.replica(
        &rig.stores,
        Streaming { load: gate.clone(), signals: signals.clone(), ..Streaming::default() },
    );
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let mut open = Sse::open(&app, &session).await;
    gate.0.store(true, Ordering::Relaxed);
    let stream = format!("/v1/sessions/{session}/events/stream");
    let (st, refused) = send_to(&app, request("GET", &stream, Auth::Key(KEY), None)).await;
    assert_eq!(st.as_u16(), 529);
    assert_eq!(refused["error"], json!({"type": "overloaded_error", "message": "Overloaded"}), "{refused}");
    let events = format!("/v1/sessions/{session}/events");
    let (_, sent) = send_to(&app, request("POST", &events, Auth::Key(KEY), Some(message("still")))).await;
    take(signals.as_ref(), &rig, &session).await;
    assert_eq!(as_sent(open.event(SIGNALLED).await), sent["data"][0]);
}

#[tokio::test]
async fn while_overloaded_a_new_stream_gets_529_and_an_open_one_keeps_streaming() {
    // F-5, with the gate forced.
    let Some(rig) = Rig::new().await else { return };
    let gate = Arc::new(Switch(AtomicBool::new(false)));
    let live: Arc<dyn LiveStreams> = Arc::new(LocalLive::default());
    let app = rig.replica(&rig.stores, Streaming { load: gate.clone(), ..streaming(&live) });
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let mut open = Sse::open(&app, &session).await;
    gate.0.store(true, Ordering::Relaxed);
    let stream = format!("/v1/sessions/{session}/events/stream");
    let (st, refused) = send_to(&app, request("GET", &stream, Auth::Key(KEY), None)).await;
    assert_eq!(st.as_u16(), 529);
    assert_eq!(refused["error"], json!({"type": "overloaded_error", "message": "Overloaded"}), "{refused}");
    let events = format!("/v1/sessions/{session}/events");
    let (_, sent) = send_to(&app, request("POST", &events, Auth::Key(KEY), Some(message("still")))).await;
    take(&live, &rig, &session).await;
    assert_eq!(as_sent(open.event(PUSHED).await), sent["data"][0]);
}

/// The statements a pool runs, in order.
#[derive(Default)]
struct Seen(Arc<Mutex<Vec<String>>>);

impl PgObserver for Seen {
    fn statements(&self) -> Box<dyn Instrumentation> {
        Box::new(Recorder(self.0.clone()))
    }

    fn connect_failed(&self, _: &diesel::ConnectionError) {}
}

struct Recorder(Arc<Mutex<Vec<String>>>);

impl Instrumentation for Recorder {
    fn on_connection_event(&mut self, event: InstrumentationEvent<'_>) {
        if let InstrumentationEvent::StartQuery { query, .. } = event {
            self.0.lock().push(query.to_string());
        }
    }
}

#[tokio::test]
async fn with_a_read_replica_only_the_events_list_reads_it() {
    // E-3: the list on the replica; sends and stamps on the primary; a stream reads neither.
    let Some(rig) = Rig::new().await else { return };
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
    let seen = Seen::default();
    let statements = seen.0.clone();
    let replica = PgBackend::connect_observed(&url, PoolSettings::default(), Arc::new(seen)).await.unwrap();
    let stores = rig.stores.clone().reading_events_from(replica);
    let live: Arc<dyn LiveStreams> = Arc::new(LocalLive::default());
    let app = rig.replica(&stores, streaming(&live));
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let mut stream = Sse::open(&app, &session).await;
    let events = format!("/v1/sessions/{session}/events");
    let (_, sent) = send_to(&app, request("POST", &events, Auth::Key(KEY), Some(message("primary")))).await;
    take(&live, &rig, &session).await;
    assert_eq!(as_sent(stream.event(PUSHED).await), sent["data"][0]);
    assert_eq!(statements.lock().clone(), Vec::<String>::new(), "no send, stamp or stream read the replica");

    let (st, listed) = send_to(&app, request("GET", &events, Auth::Key(KEY), None)).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(listed["data"].as_array().unwrap().len(), 1);
    let read = statements.lock().clone();
    assert_eq!(read.len(), 2, "{read:?}");
    assert!(read[0].contains("FROM \"sessions\""), "the session check: {}", read[0]);
    assert!(read[1].contains("FROM session_events"), "the page: {}", read[1]);
}

#[tokio::test]
async fn a_message_racing_a_delete_lands_before_it_or_is_refused_and_leaves_no_event() {
    // E-4, looped: the message is accepted and the delete then removes it, or
    // the message finds no session; either way no event outlives the session
    // and its work item reads stopped.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    let ws = WorkspaceId::new(&rig.ws);
    let mut outcomes = std::collections::BTreeSet::new();
    for _ in 0..10 {
        let session = rig.session(&env, json!({})).await;
        let events = format!("/v1/sessions/{session}/events");
        let delete = format!("/v1/sessions/{session}");
        let ((sent, _), (deleted, _)) = tokio::join!(
            rig.call("POST", &events, Auth::Key(KEY), Some(message("race"))),
            rig.call("DELETE", &delete, Auth::Key(KEY), None),
        );
        assert_eq!(deleted, StatusCode::OK);
        assert!(matches!(sent, StatusCode::OK | StatusCode::NOT_FOUND), "{sent}");
        outcomes.insert(sent.as_u16());
        let id = SessionId::parse(&session).unwrap();
        // Every row, processed or not.
        assert!(
            rig.stores.session_events.step_events(&ws, &id).await.unwrap().is_empty(),
            "no event outlives its session"
        );
        let (_, item) =
            rig.call("GET", &format!("/v1/environments/{env}/work/{session}"), Auth::Key(KEY), None).await;
        assert_eq!(item["state"], "stopped");
    }
    println!("outcomes seen: {outcomes:?}");
}

#[tokio::test]
async fn a_running_session_is_not_deleted() {
    // E-4: the delete answers 409 and keeps the session and its events.
    let Some(rig) = Rig::new().await else { return };
    let env = rig.environment("cloud").await;
    let session = rig.session(&env, json!({})).await;
    let (ws, id) = (WorkspaceId::new(&rig.ws), SessionId::parse(&session).unwrap());
    let read = rig.stores.sessions.get(&ws, &id).await.unwrap();
    let running = sessions::Session { status: sessions::SessionStatus::Running, ..read.clone() };
    rig.stores.sessions.replace(&ws, &read, running, &[]).await.unwrap();
    let (st, refused) = rig.call("DELETE", &format!("/v1/sessions/{session}"), Auth::Key(KEY), None).await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(refused["error"]["message"], "cannot delete a running session");
    let (st, _) = rig.call("GET", &format!("/v1/sessions/{session}"), Auth::Key(KEY), None).await;
    assert_eq!(st, StatusCode::OK);
}
