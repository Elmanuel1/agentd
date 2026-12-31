//! Whether the client stopped the session while a step runs. While its model
//! call runs, the session's signals are heard: a `user.interrupt` in the log
//! cancels the call, as live does.

use std::collections::HashSet;
use std::sync::Arc;

use sessions::events::{Event, EventId};
use sessions::signals::Signal;
use sessions::steps::{Claim, StepEnd};
use sessions::store::{SessionEventLog, StoreError};
use sessions::types::SessionId;
use shared::{BackendError, WorkspaceId};
use tokio::sync::broadcast::{self, error::RecvError};

use super::Loop;
use super::take::is_interrupt;
use super::turn::batch;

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

    /// End the step of a thread the client stopped: the session's own step
    /// answers its open calls, and this thread's next one runs none.
    pub(super) async fn stand_down(&self, claim: &Claim) -> Result<(), BackendError> {
        self.commit(claim, StepEnd::Again, &batch(Vec::new(), Vec::new(), Vec::new()), None).await?;
        Ok(())
    }
}

impl Watch {
    /// Whether the client interrupted since the step read the log.
    pub(super) async fn stopped(&self) -> Result<bool, StoreError> {
        let last = self.log.last_interrupt(&self.ws, &self.id).await?;
        Ok(last.is_some_and(|id| !self.known.contains(&id)))
    }

    /// Resolve once the client interrupts; until then, pend. The log is read
    /// on each signal or missed signal since the watch began, so
    /// [`Self::stopped`] is asked first.
    pub(super) async fn interrupted(&mut self) {
        loop {
            match self.rx.recv().await {
                Ok(s) if s.session != self.id => continue,
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return std::future::pending().await,
            }
            if self.stopped_since().await {
                return;
            }
        }
    }

    /// [`Self::stopped`] for a call already sent: a read that fails says no,
    /// since the call would run twice if its step failed.
    pub(super) async fn stopped_since(&self) -> bool {
        self.stopped().await.unwrap_or_else(|e| {
            tracing::warn!(session = %self.id, error = %e, "loop: could not read the log for interrupts");
            false
        })
    }
}

#[cfg(test)]
mod tests;
