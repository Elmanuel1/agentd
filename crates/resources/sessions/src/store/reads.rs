//! A session's event log, as it is read.

use shared::ports::BoxFuture;
use shared::{Pagination, Timestamp, WorkspaceId};
use std::future::Future;

use super::{EventFilter, StoreError};
use crate::events::Event;
use crate::types::SessionId;

/// A session's event log, read.
pub trait SessionEventReads: Send + Sync {
    /// Full event history, append order.
    fn events<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>>;
    /// The client events the agent has not taken yet, append order.
    fn unprocessed_events<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>>;
    /// One page of the events `filter` keeps, in its order.
    fn events_page<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        filter: &'a EventFilter,
        page: &'a Pagination,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>>;
    /// Up to `limit` events processed at or after `since`, past the first
    /// `skip`, oldest processed first; `NotFound` on the first page (`skip` 0)
    /// once the session is gone, an empty page on a later one.
    fn processed_since<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        since: Timestamp,
        skip: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>>;
}

/// What an adapter implements to provide [`SessionEventReads`]; the methods are documented there.
pub trait NativeSessionEventReads: Send + Sync {
    fn events(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
    ) -> impl Future<Output = Result<Vec<Event>, StoreError>> + Send;
    fn unprocessed_events(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
    ) -> impl Future<Output = Result<Vec<Event>, StoreError>> + Send;
    fn events_page(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        filter: &EventFilter,
        page: &Pagination,
    ) -> impl Future<Output = Result<Vec<Event>, StoreError>> + Send;
    fn processed_since(
        &self,
        ws: &WorkspaceId,
        id: &SessionId,
        since: Timestamp,
        skip: usize,
        limit: usize,
    ) -> impl Future<Output = Result<Vec<Event>, StoreError>> + Send;
}

impl<T: NativeSessionEventReads> SessionEventReads for T {
    fn events<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
        Box::pin(NativeSessionEventReads::events(self, ws, id))
    }
    fn unprocessed_events<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
        Box::pin(NativeSessionEventReads::unprocessed_events(self, ws, id))
    }
    fn events_page<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        filter: &'a EventFilter,
        page: &'a Pagination,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
        Box::pin(NativeSessionEventReads::events_page(self, ws, id, filter, page))
    }
    fn processed_since<'a>(
        &'a self,
        ws: &'a WorkspaceId,
        id: &'a SessionId,
        since: Timestamp,
        skip: usize,
        limit: usize,
    ) -> BoxFuture<'a, Result<Vec<Event>, StoreError>> {
        Box::pin(NativeSessionEventReads::processed_since(self, ws, id, since, skip, limit))
    }
}
