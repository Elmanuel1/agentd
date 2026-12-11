//! One session's tail on this replica: it sends each event its live stream
//! carries, in the live stream's order, reads the live stream's history for a
//! gap, and ends on an archive or a delete.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shared::{Timestamp, WorkspaceId};
use tokio::sync::{broadcast, mpsc};

use super::metrics::StreamMetrics;
use super::sent::Sent;
use super::{Streams, Tails};
use crate::events::Event;
use crate::live::{LiveEntry, LiveItem, LiveStreams, Mark, Notice};
use crate::store::{SessionEventLog, SessionsStore};
use crate::types::SessionId;

/// How long a tail waits before it reads again after a failed read, doubling up to [`RETRY_MOST`].
const RETRY: Duration = Duration::from_secs(1);
const RETRY_MOST: Duration = Duration::from_secs(30);

pub(super) struct Follow {
    pub(super) events: Arc<dyn SessionEventLog>,
    pub(super) store: Arc<dyn SessionsStore>,
    pub(super) live: Arc<dyn LiveStreams>,
    tails: Tails,
    pub(super) metrics: StreamMetrics,
    pub(super) ws: WorkspaceId,
    pub(super) id: SessionId,
    pub(super) tx: broadcast::Sender<Event>,
    /// The session was not archived when its first stream here opened.
    pub(super) ends_on_archive: bool,
    /// Notices were dropped while this tail was full.
    behind: Arc<AtomicBool>,
    /// A read of the live stream or the log failed, and is tried again.
    pub(super) failed: bool,
    /// Where the tail stands in the live stream; `None` while the stream had no key.
    pub(super) at: Option<Mark>,
    pub(super) sent: Sent,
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
        store: Arc<dyn SessionsStore>,
        live: Arc<dyn LiveStreams>,
        streams: &Streams,
        ws: WorkspaceId,
        id: SessionId,
        tx: broadcast::Sender<Event>,
    ) -> Self {
        Self {
            events,
            store,
            live,
            tails: streams.tails.clone(),
            metrics: streams.metrics.clone(),
            ws,
            id,
            tx,
            ends_on_archive: false,
            behind: Arc::default(),
            failed: false,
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

    pub(super) fn behind(mut self, behind: &Arc<AtomicBool>) -> Self {
        self.behind = behind.clone();
        self
    }

    /// Follow from `mark` until the session ends or its last subscriber here leaves.
    pub(super) async fn run(mut self, mut inbox: mpsc::Receiver<Notice>, mark: Option<Mark>, first: Next) {
        self.at = mark;
        let (mut next, mut wait) = (first, RETRY);
        loop {
            match next {
                Next::Go => {}
                Next::Archived => {
                    self.read_log(self.at.clone()).await;
                    // The stream ends after the log's last events, once they are read.
                    while self.failed {
                        tokio::time::sleep(wait).await;
                        if inbox.is_closed() {
                            break;
                        }
                        wait = (wait * 2).min(RETRY_MOST);
                        self.read_log(self.at.clone()).await;
                    }
                    return self.close();
                }
                Next::End => return self.close(),
            }
            let notice = match self.failed {
                false => {
                    wait = RETRY;
                    inbox.recv().await
                }
                // A failed read is tried again on its own: an idle session sends no notice.
                true => match tokio::time::timeout(wait, inbox.recv()).await {
                    Ok(notice) => notice,
                    Err(_) => {
                        wait = (wait * 2).min(RETRY_MOST);
                        Some(Notice::Missed(None))
                    }
                },
            };
            let Some(notice) = notice else { break };
            match &notice {
                Notice::Appended { epoch, entries, .. } => {
                    let numbers: Vec<u64> = entries.iter().map(|e| e.n).collect();
                    tracing::debug!(session = %self.id, at = ?self.at, %epoch, ?numbers, "sessions: a tail heard entries");
                }
                Notice::Missed(of) => {
                    tracing::debug!(session = %self.id, ?of, "sessions: a tail may have missed entries")
                }
            }
            next = match notice {
                Notice::Appended { epoch, entries, .. } => self.appended(&epoch, &entries).await,
                Notice::Missed(_) => self.caught_up().await,
            };
            if matches!(next, Next::Go) && self.behind.swap(false, Ordering::Relaxed) {
                next = self.caught_up().await;
            }
        }
        self.live.unlisten(&self.ws, &self.id);
    }

    #[tracing::instrument(skip_all, name = "sessions.service::stream::follow::appended")]
    async fn appended(&mut self, epoch: &str, entries: &[LiveEntry]) -> Next {
        let top = match &self.at {
            Some(at) if at.epoch == epoch => at.top,
            // No key when the stream started: every entry of the first epoch is after it,
            // unless a read is pending, which may have missed an epoch.
            None if self.failed => return self.recover().await,
            None => 0,
            // The key was made again: entries of the last epoch may be lost.
            Some(_) => {
                // An archived end fills once, as the stream ends.
                if self.ends_on_archive && entries.iter().any(|e| matches!(e.item, LiveItem::Archived)) {
                    return Next::Archived;
                }
                if let next @ (Next::Archived | Next::End) = self.recover().await {
                    return next;
                }
                // The fill sent what the log holds; a deleted end among the entries still ends the stream.
                return match entries.iter().any(|e| matches!(e.item, LiveItem::Deleted)) {
                    true => self.deleted(),
                    false => Next::Go,
                };
            }
        };
        let fresh: Vec<LiveEntry> = entries.iter().filter(|e| e.n > top).cloned().collect();
        if fresh.is_empty() {
            return Next::Go;
        }
        // The numbers after `top` with none skipped, or the gap is read from the history.
        match fresh.iter().zip(top + 1..).all(|(e, n)| e.n == n) {
            true => self.apply(epoch, fresh),
            false => self.read_history(epoch, top).await,
        }
    }

    pub(super) fn apply(&mut self, epoch: &str, entries: Vec<LiveEntry>) -> Next {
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

    /// Take the tail off the list, unless another replaced it.
    pub(super) fn unlist(&self) {
        let (mut tails, key) = (self.tails.lock(), (self.id.clone(), self.ends_on_archive));
        if tails.get(&key).is_some_and(|t| t.tx.same_channel(&self.tx)) {
            tails.remove(&key);
        }
    }

    /// End every stream of the session here: they end once the tail's
    /// senders are gone.
    fn close(self) {
        self.unlist();
        self.live.unlisten(&self.ws, &self.id);
    }
}
