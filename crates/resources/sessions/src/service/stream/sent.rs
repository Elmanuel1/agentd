//! The ids of the events a tail sent last, so it sends each once: the feed
//! delivers at least once, and a fill reads again what may have been sent.

use std::collections::{HashSet, VecDeque};

use shared::Timestamp;

use super::follow::{Follow, Next};
use crate::events::{Event, EventId, SessionEvent};

/// The event ids a tail remembers.
const REMEMBERED: usize = 1000;

/// The ids of the latest events sent.
#[derive(Default)]
pub(super) struct Sent {
    order: VecDeque<EventId>,
    ids: HashSet<EventId>,
}

impl Sent {
    /// Remember `id`; false when it was sent already.
    pub(super) fn insert(&mut self, id: &EventId) -> bool {
        if !self.ids.insert(id.clone()) {
            return false;
        }
        self.order.push_back(id.clone());
        if self.order.len() > REMEMBERED
            && let Some(old) = self.order.pop_front()
        {
            self.ids.remove(&old);
        }
        true
    }
}

impl Follow {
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
}
