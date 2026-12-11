//! The change feed's appends to the sessions' live streams: each event of
//! `session_events` once it is processed, and an end when a session is
//! archived or deleted. Both read their changes in commit order per session.

use std::sync::Arc;

use serde_json::Value;
use shared::ports::changes::{Change, ChangeOp, NativeChangeHandler, Source};
use shared::{BackendError, Timestamp, WorkspaceId};

use crate::events::Event;
use crate::live::{LiveItem, LiveStreams};
use crate::types::SessionId;

/// Appends each processed event to its session's live stream.
pub struct LiveEvents(pub Arc<dyn LiveStreams>);

/// Appends an end to a session's live stream when it is archived or deleted.
pub struct LiveEnds(pub Arc<dyn LiveStreams>);

impl std::fmt::Debug for LiveEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveEvents")
    }
}

impl std::fmt::Debug for LiveEnds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LiveEnds")
    }
}

impl NativeChangeHandler for LiveEvents {
    fn source(&self) -> Source {
        Source::Table("session_events".into())
    }

    fn keyed(&self) -> bool {
        true
    }

    #[tracing::instrument(skip_all, name = "sessions.live_feed::handle", err(Debug, level = "debug"))]
    async fn handle(&self, change: &Change) -> Result<(), BackendError> {
        // An insert, or the stamp that processes a client event (the table's only update).
        let Some(row) =
            change.after.as_ref().filter(|_| matches!(change.op, ChangeOp::Insert | ChangeOp::Update))
        else {
            return Ok(());
        };
        let (Some((ws, id)), Some(event)) =
            (session_of(row), doc(row).and_then(|d| serde_json::from_value::<Event>(d).ok()))
        else {
            tracing::error!(table = "session_events", "sessions: a change does not decode; passed over");
            return Ok(());
        };
        if event.processed_at.is_none() {
            return Ok(());
        }
        let committed_at = change.position.as_ref().map_or_else(Timestamp::now, |p| p.committed_at);
        tracing::debug!(session = %id, event = event.id.as_str(), "sessions: the change feed appends an event to its live stream");
        self.0.append(&ws, &id, &[LiveItem::Event { event: Box::new(event), committed_at }]).await
    }
}

impl NativeChangeHandler for LiveEnds {
    fn source(&self) -> Source {
        Source::Table("sessions".into())
    }

    fn keyed(&self) -> bool {
        true
    }

    #[tracing::instrument(skip_all, name = "sessions.live_feed::handle", err(Debug, level = "debug"))]
    async fn handle(&self, change: &Change) -> Result<(), BackendError> {
        let archived = |row: Option<&Value>| {
            row.and_then(doc).and_then(|d| d.get("archived_at").cloned()).is_some_and(|at| !at.is_null())
        };
        let end = match change.op {
            ChangeOp::Delete => change.before.as_ref().map(|row| (row, LiveItem::Deleted)),
            ChangeOp::Update if archived(change.after.as_ref()) && !archived(change.before.as_ref()) => {
                change.after.as_ref().map(|row| (row, LiveItem::Archived))
            }
            _ => None,
        };
        let Some((row, item)) = end else { return Ok(()) };
        let Some((ws, id)) = session_of(row) else {
            tracing::error!(table = "sessions", "sessions: a change names no session; passed over");
            return Ok(());
        };
        tracing::debug!(session = %id, ?item, "sessions: the change feed appends an end to its live stream");
        self.0.append(&ws, &id, &[item]).await
    }
}

fn session_of(row: &Value) -> Option<(WorkspaceId, SessionId)> {
    let ws = row.get("workspace_id").and_then(Value::as_str)?;
    let id = row.get("session_id").and_then(Value::as_str).and_then(|s| SessionId::parse(s).ok())?;
    Some((WorkspaceId::new(ws), id))
}

/// A row's `doc` column, which Debezium sends as JSON text.
fn doc(row: &Value) -> Option<Value> {
    let doc = row.get("doc")?;
    match doc.as_str() {
        Some(text) => serde_json::from_str(text).ok(),
        None => Some(doc.clone()),
    }
}
