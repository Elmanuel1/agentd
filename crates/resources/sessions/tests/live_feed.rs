//! The change feed's appends to the live streams, from Debezium records as
//! the connector writes them: the key columns, `doc` as JSON text, and the
//! source's commit time.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;

use serde_json::{Value, json};
use sessions::events::{AgentEvent, Event, EventPayload};
use sessions::live::{LiveEntry, LiveItem, LiveStreams, LocalLive, Mark, NativeLiveStreams};
use sessions::live_feed::{LiveEnds, LiveEvents};
use sessions::{Session, SessionId};
use shared::ports::changes::{Change, ChangeHandler};
use shared::{Timestamp, WorkspaceId};

fn ws() -> WorkspaceId {
    WorkspaceId::new("wrkspc_feed")
}

/// A Debezium record of `table`, committed at `ts_ms`.
fn record(table: &str, op: &str, before: Value, after: Value, ts_ms: i64) -> Change {
    Change::from_debezium(&json!({"payload": {
        "op": op,
        "before": before,
        "after": after,
        "source": {"table": table, "lsn": 42, "txId": 7, "ts_ms": ts_ms},
    }}))
    .unwrap()
}

fn row(id: &SessionId, doc: &impl serde::Serialize) -> Value {
    json!({"workspace_id": "wrkspc_feed", "session_id": id.as_str(), "doc": serde_json::to_string(doc).unwrap()})
}

fn agent() -> Event {
    Event::new(EventPayload::Agent(AgentEvent::Message { content: vec![] }))
}

fn session(id: &SessionId, archived_at: Option<Timestamp>) -> Session {
    let mut s: Session =
        serde_json::from_str(include_str!("../../../../conformance/fixtures/session.create.json")).unwrap();
    s.id = id.clone();
    s.archived_at = archived_at;
    s
}

struct Rig {
    live: Arc<LocalLive>,
    events: Arc<dyn ChangeHandler>,
    ends: Arc<dyn ChangeHandler>,
}

fn rig() -> Rig {
    let live = Arc::new(LocalLive::default());
    let shared: Arc<dyn LiveStreams> = live.clone();
    Rig { live, events: Arc::new(LiveEvents(shared.clone())), ends: Arc::new(LiveEnds(shared)) }
}

impl Rig {
    /// Every entry of the session's live stream.
    async fn entries(&self, id: &SessionId) -> Vec<LiveEntry> {
        let Some(Mark { epoch, .. }) = NativeLiveStreams::mark(self.live.as_ref(), &ws(), id).await.unwrap()
        else {
            return vec![];
        };
        NativeLiveStreams::history(self.live.as_ref(), &ws(), id, &epoch, 0).await.unwrap().unwrap()
    }
}

#[tokio::test]
async fn a_processed_insert_is_appended_with_its_commit_time() {
    // LS-1
    let (rig, id) = (rig(), SessionId::generate());
    let event = Event { processed_at: Some(Timestamp::now()), ..agent() };
    let insert = record("session_events", "c", Value::Null, row(&id, &event), 1_700_000_000_123);
    rig.events.handle(&insert).await.unwrap();
    let entries = rig.entries(&id).await;
    assert_eq!(entries.len(), 1);
    let LiveItem::Event { event: sent, committed_at } = &entries[0].item else { panic!("an event") };
    assert_eq!(**sent, event);
    assert_eq!(committed_at.as_datetime().timestamp_millis(), 1_700_000_000_123);
}

#[tokio::test]
async fn an_unprocessed_insert_is_not_appended() {
    // LS-1: a queued client event reaches the stream with its stamp.
    let (rig, id) = (rig(), SessionId::generate());
    let queued = agent();
    let insert = record("session_events", "c", Value::Null, row(&id, &queued), 1_700_000_000_000);
    rig.events.handle(&insert).await.unwrap();
    assert!(rig.entries(&id).await.is_empty());
}

#[tokio::test]
async fn a_stamp_is_appended() {
    // LS-1
    let (rig, id) = (rig(), SessionId::generate());
    let queued = agent();
    let stamped = Event { processed_at: Some(Timestamp::now()), ..queued.clone() };
    let update = record("session_events", "u", row(&id, &queued), row(&id, &stamped), 1_700_000_000_000);
    rig.events.handle(&update).await.unwrap();
    let entries = rig.entries(&id).await;
    assert!(
        matches!(&entries[..], [LiveEntry { n: 1, item: LiveItem::Event { event, .. } }] if **event == stamped)
    );
}

#[tokio::test]
async fn a_row_that_does_not_decode_is_passed_over() {
    let (rig, id) = (rig(), SessionId::generate());
    let bad = json!({"workspace_id": "wrkspc_feed", "session_id": id.as_str(), "doc": "{\"type\": 7}"});
    let insert = record("session_events", "c", Value::Null, bad, 1_700_000_000_000);
    rig.events.handle(&insert).await.unwrap();
    assert!(rig.entries(&id).await.is_empty());
}

#[tokio::test]
async fn an_archive_appends_an_archived_end_once() {
    // LS-2: only the update that sets `archived_at`.
    let (rig, id) = (rig(), SessionId::generate());
    let (open, archived) = (session(&id, None), session(&id, Some(Timestamp::now())));
    let archive = record("sessions", "u", row(&id, &open), row(&id, &archived), 1_700_000_000_000);
    rig.ends.handle(&archive).await.unwrap();
    let later = record("sessions", "u", row(&id, &archived), row(&id, &archived), 1_700_000_000_000);
    rig.ends.handle(&later).await.unwrap();
    let unarchived = record("sessions", "u", row(&id, &open), row(&id, &open), 1_700_000_000_000);
    rig.ends.handle(&unarchived).await.unwrap();
    let items: Vec<LiveItem> = rig.entries(&id).await.into_iter().map(|e| e.item).collect();
    assert_eq!(items, [LiveItem::Archived]);
}

#[tokio::test]
async fn a_delete_appends_a_deleted_end() {
    // LS-2
    let (rig, id) = (rig(), SessionId::generate());
    let delete = record("sessions", "d", row(&id, &session(&id, None)), Value::Null, 1_700_000_000_000);
    rig.ends.handle(&delete).await.unwrap();
    let items: Vec<LiveItem> = rig.entries(&id).await.into_iter().map(|e| e.item).collect();
    assert_eq!(items, [LiveItem::Deleted]);
}
