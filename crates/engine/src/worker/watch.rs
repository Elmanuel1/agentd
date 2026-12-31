//! Whether the client stopped the session while a step runs. While its model
//! call runs, the session's signals are heard: a `user.interrupt` in the log
//! cancels the call, as live does.

use std::collections::HashSet;
use std::sync::Arc;

use sessions::events::{Event, EventId};
use sessions::signals::Signal;
use sessions::steps::Claim;
use sessions::store::{EventFilter, SessionEventLog, StoreError};
use sessions::types::SessionId;
use shared::{Order, Pagination, WorkspaceId};
use tokio::sync::broadcast::{self, error::RecvError};

use super::Loop;
use super::take::is_interrupt;

/// A session's interrupts since a step read its log.
pub(super) struct Watch {
    rx: broadcast::Receiver<Signal>,
    log: Arc<dyn SessionEventLog>,
    ws: WorkspaceId,
    id: SessionId,
    /// The interrupts the step read.
    known: HashSet<EventId>,
}

impl Loop {
    /// Watch `claim`'s session, whose step read `log`.
    pub(super) fn watch(&self, claim: &Claim, log: &[Event]) -> Watch {
        Watch {
            rx: self.signals.subscribe(),
            log: self.stores.log.clone(),
            ws: claim.workspace.clone(),
            id: claim.session.clone(),
            known: log.iter().filter(|e| is_interrupt(e)).map(|e| e.id.clone()).collect(),
        }
    }
}

impl Watch {
    /// Whether an interrupt is queued, or the session's own step took one
    /// since. The queue is read first, so one taken between the reads shows in
    /// the second.
    pub(super) async fn stopped(&self) -> Result<bool, StoreError> {
        if self.log.unprocessed_events(&self.ws, &self.id).await?.iter().any(is_interrupt) {
            return Ok(true);
        }
        let filter = EventFilter {
            order: Order::Desc,
            types: vec!["user.interrupt".into()],
            ..EventFilter::default()
        };
        let page = Pagination { limit: 1, offset: 0 };
        let last = self.log.events_page(&self.ws, &self.id, &filter, &page).await?;
        Ok(last.first().is_some_and(|e| !self.known.contains(&e.id)))
    }

    /// Resolve once the client interrupts; until then, pend. The log is read
    /// first, for an interrupt sent before the watch subscribed, and again on
    /// each signal or missed signal.
    pub(super) async fn interrupted(&mut self) {
        let mut heard = false;
        loop {
            if std::mem::replace(&mut heard, true) {
                match self.rx.recv().await {
                    Ok(s) if s.session != self.id => continue,
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return std::future::pending().await,
                }
            }
            match self.stopped().await {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(session = %self.id, error = %e, "loop: could not read the log for interrupts");
                }
            }
        }
    }
}
