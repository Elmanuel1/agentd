use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};

use super::Tails;
use crate::events::Event;
use crate::live::Notice;
use crate::types::SessionId;

/// One listener on a session's events; the session's tail goes when its
/// last listener does.
#[derive(Debug)]
pub struct Subscription {
    pub(super) rx: broadcast::Receiver<Event>,
    /// Keeps the tail running while this listener is.
    pub(super) inbox: mpsc::Sender<Notice>,
    pub(super) tails: Tails,
    pub(super) key: (SessionId, bool),
}

impl Subscription {
    /// The next event; an error ends the stream (archived, deleted, or fell behind).
    #[tracing::instrument(
        skip_all,
        name = "sessions.service::stream::subscription::recv",
        err(Debug, level = "debug")
    )]
    pub async fn recv(&mut self) -> Result<Event, RecvError> {
        self.rx.recv().await
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut tails = self.tails.lock();
        // Only the tail this listener joined, not one that replaced it.
        if !tails.get(&self.key).is_some_and(|t| t.inbox.same_channel(&self.inbox)) {
            return;
        }
        // Counted under the lock, so two last listeners leaving at once still take the tail off.
        let last = tails.get_mut(&self.key).is_some_and(|t| {
            t.subscribers -= 1;
            t.subscribers == 0
        });
        if last {
            // With the listed sender gone too, the tail's inbox closes and it stops.
            tails.remove(&self.key);
        }
    }
}
