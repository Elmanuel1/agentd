//! One session's tail on this replica: it sends each event its live stream
//! carries, in the live stream's order, reads the live stream's history for a
//! gap, and ends on an archive or a delete.

use std::sync::Arc;

use shared::{Timestamp, WorkspaceId};
use tokio::sync::{broadcast, mpsc};

use super::metrics::{Source, StreamMetrics};
use super::sent::Sent;
use super::{Streams, Tails};
use crate::events::{Event, SessionEvent};
use crate::live::{LiveEntry, LiveItem, LiveStreams, Mark, Notice};
use crate::store::SessionEventLog;
use crate::types::SessionId;

/// One session's tail on this replica.
pub(super) struct Follow {
    pub(super) events: Arc<dyn SessionEventLog>,
    pub(super) live: Arc<dyn LiveStreams>,
    tails: Tails,
    pub(super) metrics: StreamMetrics,
    pub(super) ws: WorkspaceId,
    pub(super) id: SessionId,
    tx: broadcast::Sender<Event>,
    /// The session was not archived when its first stream here opened.
    ends_on_archive: bool,
    /// Where the tail stands in the live stream; `None` while the stream had no key.
    pub(super) at: Option<Mark>,
    sent: Sent,
    /// When the stream opened, then the latest `processed_at` sent.
    pub(super) since: Timestamp,
    pub(super) sent_any: bool,
}

/// What the tail does after a notice.
pub(super) enum Next {
    Go,
    /// Send what the log holds, then end.
    Archived,
    End,
}

impl Follow {
    pub(super) fn new(
        events: Arc<dyn SessionEventLog>,
        live: Arc<dyn LiveStreams>,
        streams: &Streams,
        ws: WorkspaceId,
        id: SessionId,
        tx: broadcast::Sender<Event>,
    ) -> Self {
        Self {
            events,
            live,
            tails: streams.tails.clone(),
            metrics: streams.metrics.clone(),
            ws,
            id,
            tx,
            ends_on_archive: false,
            at: None,
            sent: Sent::default(),
            since: Timestamp::now(),
            sent_any: false,
        }
    }

    pub(super) fn ends_on_archive(mut self, ends: bool) -> Self {
        self.ends_on_archive = ends;
        self
    }

    /// Follow from `mark` until the session ends or its last subscriber here leaves.
    pub(super) async fn run(mut self, mut inbox: mpsc::UnboundedReceiver<Notice>, mark: Option<Mark>) {
        self.at = mark;
        while let Some(notice) = inbox.recv().await {
            let next = match notice {
                Notice::Appended { epoch, entries, .. } => self.appended(&epoch, &entries).await,
                Notice::Missed(_) => self.caught_up().await,
            };
            match next {
                Next::Go => {}
                Next::Archived => {
                    self.fill().await;
                    return self.close();
                }
                Next::End => return self.close(),
            }
        }
        self.live.unlisten(&self.ws, &self.id);
    }

    async fn appended(&mut self, epoch: &str, entries: &[LiveEntry]) -> Next {
        let top = match &self.at {
            Some(at) if at.epoch == epoch => at.top,
            // No key when the stream started: every entry of the first epoch is after it.
            None => 0,
            // The key was made again: entries of the last epoch may be lost.
            Some(_) => return self.fill().await,
        };
        let fresh: Vec<LiveEntry> = entries.iter().filter(|e| e.n > top).cloned().collect();
        match fresh.first() {
            None => Next::Go,
            Some(first) if first.n == top + 1 => self.apply(epoch, fresh),
            Some(_) => self.from_history(epoch, top).await,
        }
    }

    /// Read what the subscription may have missed.
    async fn caught_up(&mut self) -> Next {
        let at = match self.at.clone() {
            Some(at) => at,
            None => match self.live.mark(&self.ws, &self.id).await {
                Ok(Some(mark)) => Mark { top: 0, ..mark },
                Ok(None) => return Next::Go,
                Err(e) => {
                    tracing::warn!(session = %self.id, error = %e, "sessions: could not read the live stream");
                    return Next::Go;
                }
            },
        };
        self.from_history(&at.epoch, at.top).await
    }

    async fn from_history(&mut self, epoch: &str, after: u64) -> Next {
        match self.live.history(&self.ws, &self.id, epoch, after).await {
            Ok(Some(entries)) => {
                self.metrics.filled(Source::History);
                self.apply(epoch, entries)
            }
            Ok(None) => self.fill().await,
            Err(e) => {
                tracing::warn!(session = %self.id, error = %e, "sessions: could not read the live stream's history");
                Next::Go
            }
        }
    }

    fn apply(&mut self, epoch: &str, entries: Vec<LiveEntry>) -> Next {
        for entry in entries {
            self.at = Some(Mark { epoch: epoch.to_owned(), top: entry.n });
            match entry.item {
                LiveItem::Event { event, committed_at } => self.send(*event, Some(committed_at)),
                LiveItem::Archived if self.ends_on_archive => return Next::Archived,
                LiveItem::Archived => {}
                LiveItem::Deleted => return self.deleted(),
            }
        }
        Next::Go
    }

    /// Send `event` unless it was sent; `committed_at` measures its delivery.
    pub(super) fn send(&mut self, event: Event, committed_at: Option<Timestamp>) {
        if !self.sent.insert(&event.id) {
            return;
        }
        if let Some(at) = event.processed_at.filter(|at| !self.sent_any || *at > self.since) {
            self.since = at;
        }
        self.sent_any = true;
        if let Some(committed_at) = committed_at {
            self.metrics.delivered(committed_at);
        }
        // No receiver is not an error: the last subscriber is leaving.
        let _ = self.tx.send(event);
    }

    /// The session is gone: its streams get `session.deleted` last.
    pub(super) fn deleted(&mut self) -> Next {
        let mut last = Event::new(SessionEvent::Deleted {}.into());
        last.processed_at = Some(Timestamp::now());
        let _ = self.tx.send(last);
        Next::End
    }

    /// End every stream of the session here: they end once the tail's
    /// senders are gone.
    fn close(self) {
        {
            let mut tails = self.tails.lock();
            if tails.get(&self.id).is_some_and(|t| t.tx.same_channel(&self.tx)) {
                tails.remove(&self.id);
            }
        }
        self.live.unlisten(&self.ws, &self.id);
    }
}
