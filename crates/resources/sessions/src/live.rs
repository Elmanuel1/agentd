//! A session's live stream: the entries the change feed appends for it,
//! numbered within an epoch, kept a few minutes and pushed to every replica
//! listening on the session. Streams send what it carries; the log is read
//! only for what it no longer holds.

use std::future::Future;
use std::sync::Arc;

use rand::RngExt;
use serde::{Deserialize, Serialize};
use shared::ports::BoxFuture;
use shared::{BackendError, Timestamp, WorkspaceId};
use tokio::sync::broadcast;

use crate::events::Event;
use crate::types::SessionId;

mod local;

pub use local::LocalLive;

/// About how many entries a live stream keeps.
pub const KEPT: usize = 100;
/// Notices a replica holds before a slow reader lags.
pub const NOTICES: usize = 4096;

/// What a live stream carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LiveItem {
    /// A processed event, and when the transaction that wrote or processed it committed.
    Event { event: Box<Event>, committed_at: Timestamp },
    /// The session was archived.
    Archived,
    /// The session was deleted.
    Deleted,
}

/// One entry of a live stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveEntry {
    /// Its number in its epoch, from 1.
    pub n: u64,
    pub item: LiveItem,
}

/// Where a session's live stream stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mark {
    /// The epoch its key started: a key made again starts another.
    pub epoch: String,
    /// Its latest entry's number.
    pub top: u64,
}

/// What a replica hears.
#[derive(Debug, Clone)]
pub enum Notice {
    /// `entries` were appended to `session`'s live stream in `epoch`.
    Appended { session: SessionId, epoch: String, entries: Arc<[LiveEntry]> },
    /// Entries of `session`, or of every session when `None`, may have been missed.
    Missed(Option<SessionId>),
}

/// Every replica's live streams.
pub trait LiveStreams: Send + Sync {
    /// Append `items` to the session's live stream, in order, and push them to its listeners.
    fn append<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        items: &'a [LiveItem],
    ) -> BoxFuture<'a, Result<(), BackendError>>;
    /// Hear the session's entries from now on; done once the subscription is confirmed.
    fn listen<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<(), BackendError>>;
    fn unlisten(&self, ws: &WorkspaceId, id: &SessionId);
    /// Where the session's live stream stands; `None` while it has no key.
    fn mark<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<Option<Mark>, BackendError>>;
    /// The session's entries after number `after` of `epoch`; `None` once the
    /// live stream no longer holds them all or started another epoch.
    fn history<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        epoch: &'a str,
        after: u64,
    ) -> BoxFuture<'a, Result<Option<Vec<LiveEntry>>, BackendError>>;
    /// What this replica hears. A receiver that falls behind sees `Lagged`, not the notices it missed.
    fn notices(&self) -> broadcast::Receiver<Notice>;
}

/// What an adapter implements to provide [`LiveStreams`]; the methods are documented there.
pub trait NativeLiveStreams: Send + Sync {
    fn append(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        items: &[LiveItem],
    ) -> impl Future<Output = Result<(), BackendError>> + Send;
    fn listen(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
    ) -> impl Future<Output = Result<(), BackendError>> + Send;
    fn unlisten(&self, ws: &WorkspaceId, id: &SessionId);
    fn mark(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
    ) -> impl Future<Output = Result<Option<Mark>, BackendError>> + Send;
    fn history(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        epoch: &str,
        after: u64,
    ) -> impl Future<Output = Result<Option<Vec<LiveEntry>>, BackendError>> + Send;
    fn notices(&self) -> broadcast::Receiver<Notice>;
}

impl<T: NativeLiveStreams> LiveStreams for T {
    fn append<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        items: &'a [LiveItem],
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(NativeLiveStreams::append(self, ws, id, items))
    }
    fn listen<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<(), BackendError>> {
        Box::pin(NativeLiveStreams::listen(self, ws, id))
    }
    fn unlisten(&self, ws: &WorkspaceId, id: &SessionId) {
        NativeLiveStreams::unlisten(self, ws, id);
    }
    fn mark<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<Option<Mark>, BackendError>> {
        Box::pin(NativeLiveStreams::mark(self, ws, id))
    }
    fn history<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        epoch: &'a str,
        after: u64,
    ) -> BoxFuture<'a, Result<Option<Vec<LiveEntry>>, BackendError>> {
        Box::pin(NativeLiveStreams::history(self, ws, id, epoch, after))
    }
    fn notices(&self) -> broadcast::Receiver<Notice> {
        NativeLiveStreams::notices(self)
    }
}

/// A new key's epoch.
pub fn new_epoch() -> String {
    format!("{:016x}", rand::rng().random::<u64>())
}

/// `entries`, read after number `after`, when they start right after it.
pub fn whole(entries: Vec<LiveEntry>, after: u64) -> Option<Vec<LiveEntry>> {
    match entries.first() {
        Some(first) if first.n != after + 1 => None,
        _ => Some(entries),
    }
}
