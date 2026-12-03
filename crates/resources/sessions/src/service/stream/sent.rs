//! The ids of the events a tail sent, so it sends each once: the feed
//! delivers at least once, and a fill reads again what may have been sent.

use std::collections::{HashSet, VecDeque};

use shared::Timestamp;

use super::fill::MARGIN;
use super::follow::{Follow, Next};
use crate::events::{Event, EventId, SessionEvent};

/// The ids of the events sent, each kept while a fill may read it again:
/// until it was processed more than the fill's margin before the latest sent.
#[derive(Default)]
pub(super) struct Sent {
    order: VecDeque<(Timestamp, EventId)>,
    ids: HashSet<EventId>,
}

impl Sent {
    /// Remember `id`, processed `at`, and forget the ids processed before
    /// `floor`; false when it was sent already.
    pub(super) fn insert(&mut self, id: &EventId, at: Timestamp, floor: Timestamp) -> bool {
        if !self.ids.insert(id.clone()) {
            return false;
        }
        self.order.push_back((at, id.clone()));
        while self.order.front().is_some_and(|(at, _)| *at < floor) {
            if let Some((_, old)) = self.order.pop_front() {
                self.ids.remove(&old);
            }
        }
        true
    }
}

impl Follow {
    /// Send `event` unless it was sent; `committed_at` measures its delivery.
    pub(super) fn send(&mut self, event: Event, committed_at: Option<Timestamp>) {
        let since = match event.processed_at {
            Some(at) if !self.sent_any || at > self.since => at,
            _ => self.since,
        };
        // Kept from the `since` the next fill reads from, so that fill finds it sent.
        if !self.sent.insert(&event.id, event.processed_at.unwrap_or(since), since.earlier_by(MARGIN)) {
            return;
        }
        self.since = since;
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
