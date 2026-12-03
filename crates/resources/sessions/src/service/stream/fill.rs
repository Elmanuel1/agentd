//! A tail's reads of what it missed: the live stream's history for a gap,
//! and the log for what the live stream no longer holds (its key expired or
//! was made again, or the gap was trimmed, or the session was archived and its
//! last events may come after the archive). A failed read marks the tail
//! `failed`, and it reads again. A gap may hide the archived end, so a tail
//! whose streams end on the archive reads the session before the log.

use shared::BackendError;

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
    /// Where the live stream stands; a failed read marks the tail failed.
    async fn read_mark(&mut self) -> Result<Option<Mark>, BackendError> {
        self.live.mark(&self.ws, &self.id).await.inspect_err(|e| {
            tracing::warn!(session = %self.id, error = %e, "sessions: could not read the live stream");
            self.failed = true;
        })
    }

    /// The archived end's fill.
    pub(super) async fn fill(&mut self) -> Next {
        // Read first: every entry up to it is in the log the fill reads.
        match self.read_mark().await {
            Ok(mark) => self.read_log(mark).await,
            Err(_) => Next::Go,
        }
    }

    /// A fill for a gap, which may hide the archived end.
    pub(super) async fn recover(&mut self) -> Next {
        match self.read_mark().await {
            Ok(mark) => self.recover_from(mark).await,
            Err(_) => Next::Go,
        }
    }

    /// The session after the mark: an archived end past the mark reaches the
    /// tail live, and one before it was committed before this read.
    async fn recover_from(&mut self, mark: Option<Mark>) -> Next {
        if self.ends_on_archive {
            match self.store.get(&self.ws, &self.id).await {
                Ok(session) if session.archived_at.is_some() => return Next::Archived,
                Ok(_) => {}
                Err(StoreError::NotFound) => {
                    self.failed = false;
                    return self.deleted();
                }
                Err(e) => {
                    tracing::warn!(session = %self.id, error = %e, "sessions: could not read the session");
                    self.failed = true;
                    return Next::Go;
                }
            }
        }
        self.read_log(mark).await
    }

    async fn read_log(&mut self, mark: Option<Mark>) -> Next {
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
    pub(super) async fn caught_up(&mut self) -> Next {
        let at = match self.at.clone() {
            Some(at) => at,
            None => match self.read_mark().await {
                Ok(Some(mark)) => Mark { top: 0, ..mark },
                // The key may have expired with what was missed in it.
                Ok(None) => return self.recover_from(None).await,
                Err(_) => return Next::Go,
            },
        };
        self.read_history(&at.epoch, at.top).await
    }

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
