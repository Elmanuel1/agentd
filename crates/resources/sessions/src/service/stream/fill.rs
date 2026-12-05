//! A tail's reads of what it missed: the live stream's history for a gap,
//! and the log for what the live stream no longer holds (its key expired or
//! was made again, or the gap was trimmed, or the session was archived and its
//! last events may come after the archive). A failed read marks the tail
//! `failed`, and it reads again. A gap may hide the archived end, so a tail
//! whose streams end on the archive reads the session before the log.

use std::time::Duration;

use super::follow::{Follow, Next};
use super::metrics::Source;
use crate::live::Mark;
use crate::store::StoreError;

/// Events one read of the log takes.
const PAGE: usize = 1000;
/// How far before the last event sent a fill reads: each replica stamps
/// `processed_at` by its own clock, so a later event may carry an earlier time.
pub(super) const MARGIN: Duration = Duration::from_secs(5);

impl Follow {
    /// A fill for a gap, which may hide the archived end.
    #[tracing::instrument(skip_all, name = "sessions.service::stream::fill::recover")]
    pub(super) async fn recover(&mut self) -> Next {
        // The mark first: an end after it reaches the tail live, and one before it
        // was committed before the session read that follows.
        let mark = match self.live.mark(&self.ws, &self.id).await {
            Ok(mark) => mark,
            Err(e) => {
                tracing::warn!(session = %self.id, error = %e, "sessions: could not read the live stream");
                self.failed = true;
                return Next::Go;
            }
        };
        // The log's first page finds a session that is gone.
        if !self.ends_on_archive {
            return self.read_log(mark).await;
        }
        match self.ended().await {
            Ok(None) => self.read_log(mark).await,
            Ok(Some(next)) => {
                self.failed = false;
                next
            }
            Err(e) => {
                tracing::warn!(session = %self.id, error = %e, "sessions: could not read the session");
                self.failed = true;
                Next::Go
            }
        }
    }

    /// The session's end: deleted, or archived where the tail's streams end on the archive.
    #[tracing::instrument(
        skip_all,
        name = "sessions.service::stream::fill::ended",
        err(Debug, level = "debug")
    )]
    pub(super) async fn ended(&mut self) -> Result<Option<Next>, StoreError> {
        match self.store.get(&self.ws, &self.id).await {
            Ok(session) => Ok(session.archived_at.filter(|_| self.ends_on_archive).map(|_| Next::Archived)),
            Err(StoreError::NotFound) => Ok(Some(self.deleted())),
            Err(e) => Err(e),
        }
    }

    #[tracing::instrument(skip_all, name = "sessions.service::stream::fill::read_log")]
    pub(super) async fn read_log(&mut self, mark: Option<Mark>) -> Next {
        // From before the stream opened too: the writer's clock may run behind the reader's.
        let since = self.since.earlier_by(MARGIN);
        let mut skip = 0;
        loop {
            let page = match self.events.processed_since(&self.ws, &self.id, since, skip, PAGE).await {
                Ok(page) => page,
                Err(StoreError::NotFound) => {
                    self.failed = false;
                    return self.deleted();
                }
                Err(e) => {
                    tracing::warn!(session = %self.id, error = %e, "sessions: could not fill a stream from the log");
                    self.failed = true;
                    return Next::Go;
                }
            };
            let read = page.len();
            page.into_iter().for_each(|ev| self.send(ev, None));
            if read < PAGE {
                break;
            }
            skip += read;
        }
        self.metrics.filled(Source::Postgres);
        self.failed = false;
        self.at = mark;
        Next::Go
    }

    /// Read what the subscription may have missed.
    #[tracing::instrument(skip_all, name = "sessions.service::stream::fill::caught_up")]
    pub(super) async fn caught_up(&mut self) -> Next {
        // With no position, the epoch the tail sees may not be its first: the log holds what it missed.
        let Some(at) = self.at.clone() else { return self.recover().await };
        self.read_history(&at.epoch, at.top).await
    }

    #[tracing::instrument(skip_all, name = "sessions.service::stream::fill::read_history")]
    pub(super) async fn read_history(&mut self, epoch: &str, after: u64) -> Next {
        match self.live.history(&self.ws, &self.id, epoch, after).await {
            Ok(Some(entries)) => {
                self.metrics.filled(Source::History);
                self.failed = false;
                self.apply(epoch, entries)
            }
            Ok(None) => self.recover().await,
            Err(e) => {
                tracing::warn!(session = %self.id, error = %e, "sessions: could not read the live stream's history");
                self.failed = true;
                Next::Go
            }
        }
    }
}
