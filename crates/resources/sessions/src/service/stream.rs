//! Live streams. Per replica, a tail per streamed session (two, while streams
//! opened before and after its archive are open) listens on the session's
//! live stream, which the change feed appends to in commit order, and sends
//! each event to the session's subscribers here. An open stream reads nothing
//! from Postgres; only a gap the live stream no longer holds is read from the
//! log.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Once, Weak};

use opentelemetry::metrics::Meter;
use parking_lot::Mutex;
use shared::{ApiError, AuthContext, BackendError, ErrorType, WorkspaceId};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc, watch};

use super::{SessionsService, map_store, parse_id};
use crate::events::Event;
use crate::live::{LiveStreams, LocalLive, Notice};
use crate::signals::{LocalSignals, Signal, Signals};
use crate::store::{DatabaseLoad, StoreError};
use crate::types::SessionId;

mod fill;
mod follow;
mod metrics;
mod sent;
mod start;
mod subscription;

use self::follow::Follow;
use self::metrics::StreamMetrics;
use self::start::{Started, start};
pub use self::subscription::Subscription;

/// Events a subscriber holds before it falls behind and its stream ends.
const BUFFER: usize = 1024;
/// Notices a tail holds; past them it is marked behind and reads what it missed.
const HELD: usize = 64;

/// A session's tail as its subscribers and the notices reach it.
#[derive(Debug)]
struct Tail {
    tx: broadcast::Sender<Event>,
    inbox: mpsc::Sender<Notice>,
    behind: Arc<AtomicBool>,
    subscribers: usize,
    started: watch::Receiver<Started>,
}

/// A session's tails here, by whether their streams end on its archive: a
/// stream opened before the archive ends on it, one opened after ignores it.
type TailMap = HashMap<(SessionId, bool), Tail>;
type Tails = Arc<Mutex<TailMap>>;

/// How this replica hears the live streams, signals the engine, and whether it takes new streams.
pub struct Streams {
    live: Arc<dyn LiveStreams>,
    signals: Arc<dyn Signals>,
    load: Arc<dyn DatabaseLoad>,
    metrics: StreamMetrics,
    tails: Tails,
    listening: Once,
}

impl Streams {
    /// Live streams from `live`, client events signalled on `signals`; new
    /// streams refused while `load` says so; measured on `meter`.
    pub fn new(
        live: Arc<dyn LiveStreams>,
        signals: Arc<dyn Signals>,
        load: Arc<dyn DatabaseLoad>,
        meter: &Meter,
    ) -> Self {
        let metrics = StreamMetrics::new(meter);
        Self { live, signals, load, metrics, tails: Tails::default(), listening: Once::new() }
    }
}

impl std::fmt::Debug for Streams {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Streams").finish_non_exhaustive()
    }
}

impl Default for Streams {
    /// One replica's live streams, never refusing a stream.
    fn default() -> Self {
        let (live, signals) = (Arc::new(LocalLive::default()), Arc::new(LocalSignals::default()));
        Self::new(live, signals, Arc::new(Unloaded), &opentelemetry::global::meter("agentd"))
    }
}

struct Unloaded;

impl DatabaseLoad for Unloaded {
    fn overloaded(&self) -> bool {
        false
    }
}

impl SessionsService {
    /// Subscribe to live events (`GET /v1/sessions/{id}/events/stream`);
    /// `environment` as for [`Self::send_events`]. While the database is
    /// overloaded a new stream is refused and the open ones keep streaming.
    #[tracing::instrument(
        skip_all,
        name = "sessions.service::stream::subscribe",
        err(Debug, level = "debug")
    )]
    pub async fn subscribe(
        &self,
        ctx: &AuthContext,
        raw_id: &str,
        environment: Option<&str>,
    ) -> Result<Subscription, ApiError> {
        let id = parse_id(raw_id)?;
        let streams = &self.streams;
        if streams.load.overloaded() {
            return Err(ApiError::of(ErrorType::Overloaded, "the database is overloaded; retry the stream"));
        }
        let session = self.store.get(&ctx.workspace, &id).await.map_err(map_store)?.seen_from(environment)?;
        streams.listening.call_once(|| {
            drop(shared::task::spawn(dispatch(streams.live.notices(), Arc::downgrade(&streams.tails))));
        });
        let key = (id.clone(), session.archived_at.is_none());
        let (sub, mut started) = {
            let (mut map, mut starting) = (streams.tails.lock(), None);
            if !map.contains_key(&key) {
                let (tx, (notices, inbox), (ready, started)) =
                    (broadcast::channel(BUFFER).0, mpsc::channel(HELD), watch::channel(None));
                let (ws, live, behind) = (ctx.workspace.clone(), streams.live.clone(), Arc::default());
                let (events, store) = (self.events.clone(), self.store.clone());
                let follow = Follow::new(events, store, live, streams, ws, id.clone(), tx.clone());
                let follow = follow.ends_on_archive(key.1).behind(&behind);
                map.insert(key.clone(), Tail { tx, inbox: notices, behind, subscribers: 0, started });
                starting = Some(start(follow, inbox, ready));
            }
            let tail = map.get_mut(&key).ok_or_else(|| ApiError::internal("the tail was not listed"))?;
            tail.subscribers += 1;
            let (rx, inbox, tails) = (tail.tx.subscribe(), tail.inbox.clone(), streams.tails.clone());
            // Started once its first stream listens, which hears even an end the start finds.
            if let Some(starting) = starting {
                drop(shared::task::spawn(starting));
            }
            (Subscription { rx, inbox, tails, key }, tail.started.clone())
        };
        // A stream is open once its tail follows the live stream, however many requests wait on the start.
        let failed = match started.wait_for(Option::is_some).await {
            Ok(state) => match &*state {
                Some(Err(e)) => Some(e.clone()),
                _ => None,
            },
            Err(_) => Some(BackendError::new(std::io::Error::other("the stream's tail stopped"))),
        };
        match failed {
            Some(e) => Err(map_store(StoreError::Backend(e))),
            None => Ok(sub),
        }
    }

    /// Tell the engine on every replica the session has client events. A
    /// signal that cannot be sent is logged: the engine reads the log anyway.
    #[tracing::instrument(skip_all, name = "sessions.service::stream::publish")]
    pub(super) async fn publish(&self, ws: &WorkspaceId, id: &SessionId) {
        let signal = Signal { workspace: ws.clone(), session: id.clone() };
        if let Err(e) = self.streams.signals.publish(&signal).await {
            tracing::warn!(session = %id, error = %e, "sessions: could not signal the session's client events");
        }
    }
}

/// Give `notice` to `tail`, never waiting: a full tail is marked behind instead.
fn hand(tail: &Tail, notice: Notice) {
    if let Err(mpsc::error::TrySendError::Full(notice)) = tail.inbox.try_send(notice) {
        tail.behind.store(true, Ordering::Relaxed);
        // The tail may have emptied its inbox before the mark: a notice that now fits wakes it to see it.
        let _ = tail.inbox.try_send(notice);
    }
}

/// Hand each notice to its session's tail here.
#[tracing::instrument(skip_all, name = "sessions.service::stream::dispatch")]
async fn dispatch(mut rx: broadcast::Receiver<Notice>, tails: Weak<Mutex<TailMap>>) {
    loop {
        let notice = rx.recv().await;
        let Some(tails) = tails.upgrade() else { return };
        let tails = tails.lock();
        match &notice {
            Ok(n @ (Notice::Appended { session: id, .. } | Notice::Missed(Some(id)))) => {
                let both = [true, false].map(|ends| tails.get(&(id.clone(), ends)));
                both.into_iter().flatten().for_each(|t| hand(t, n.clone()));
            }
            // Notices were missed: every tail reads what it missed.
            Ok(Notice::Missed(None)) | Err(RecvError::Lagged(_)) => {
                tails.values().for_each(|t| hand(t, Notice::Missed(None)));
            }
            Err(RecvError::Closed) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_full_tail_is_marked_behind_and_the_dispatcher_does_not_wait() {
        let ((inbox, mut held), (_, started)) = (mpsc::channel(1), watch::channel(None));
        let tx = broadcast::channel(1).0;
        let tail = Tail { tx, inbox, behind: Arc::default(), subscribers: 1, started };
        hand(&tail, Notice::Missed(None));
        assert!(!tail.behind.load(Ordering::Relaxed));
        hand(&tail, Notice::Missed(None));
        assert!(tail.behind.load(Ordering::Relaxed), "the second notice did not fit");
        assert!(matches!(held.try_recv().unwrap(), Notice::Missed(None)));
    }
}
