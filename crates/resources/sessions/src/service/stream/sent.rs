//! The ids of the events a tail sent last, so it sends each once: the feed
//! delivers at least once, and a fill reads again what may have been sent.

use std::collections::{HashSet, VecDeque};

use crate::events::EventId;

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
