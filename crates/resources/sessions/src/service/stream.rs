//! Live streams. Per replica, one tail per streamed session listens on the
//! session's live stream, which the change feed appends to in commit order,
//! and sends each event to the session's subscribers here. An open stream
//! reads nothing from Postgres; only a gap the live stream no longer holds is
//! read from the log.

use std::collections::HashMap;
use std::sync::{Arc, Once, Weak};

use opentelemetry::metrics::Meter;
use parking_lot::Mutex;
use shared::{ApiError, AuthContext, ErrorType, WorkspaceId};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{broadcast, mpsc};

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

use self::follow::Follow;
use self::metrics::StreamMetrics;

/// Events a subscriber holds before it falls behind and its stream ends.
const BUFFER: usize = 1024;

/// A session's tail as its subscribers and the notices reach it.
#[derive(Debug, Clone)]
struct Tail {
    tx: broadcast::Sender<Event>,
    inbox: mpsc::UnboundedSender<Notice>,
}

type Tails = Arc<Mutex<HashMap<SessionId, Tail>>>;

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
            drop(tokio::spawn(dispatch(streams.live.notices(), Arc::downgrade(&streams.tails))));
        });
        let (tail, rx, inbox) = {
            let mut map = streams.tails.lock();
            let inbox = (!map.contains_key(&id)).then(|| {
                let (tx, inbox) = mpsc::unbounded_channel();
                map.insert(id.clone(), Tail { tx: broadcast::channel(BUFFER).0, inbox: tx });
                inbox
            });
            let tail = map.get(&id).cloned().ok_or_else(|| ApiError::internal("the tail was not listed"))?;
            let rx = tail.tx.subscribe();
            (tail, rx, inbox)
        };
        let sub =
            Subscription { rx, inbox: tail.inbox.clone(), tails: streams.tails.clone(), id: id.clone() };
        let Some(inbox) = inbox else { return Ok(sub) };
        // The stream has no replay: it starts after the latest live entry,
        // heard from before that entry is read so none falls between.
        let (ws, live) = (&ctx.workspace, &streams.live);
        let listened = live.listen(ws, &id).await;
        let mark = match listened {
            Ok(()) => live.mark(ws, &id).await.inspect_err(|_| live.unlisten(ws, &id)),
            Err(e) => Err(e),
        };
        let mark = match mark {
            Ok(mark) => mark,
            Err(e) => {
                // No tail runs for it: the next stream lists its own.
                let mut map = streams.tails.lock();
                if listed(&map, &id, &tail.inbox) {
                    map.remove(&id);
                }
                return Err(map_store(StoreError::Backend(e)));
            }
        };
        let follow = Follow::new(self.events.clone(), live.clone(), streams, ws.clone(), id, tail.tx);
        drop(tokio::spawn(follow.ends_on_archive(session.archived_at.is_none()).run(inbox, mark)));
        Ok(sub)
    }

    /// Tell the engine on every replica the session has client events. A
    /// signal that cannot be sent is logged: the engine reads the log anyway.
    pub(super) async fn publish(&self, ws: &WorkspaceId, id: &SessionId) {
        let signal = Signal { workspace: ws.clone(), session: id.clone() };
        if let Err(e) = self.streams.signals.publish(&signal).await {
            tracing::warn!(session = %id, error = %e, "sessions: could not signal the session's client events");
        }
    }
}

/// `inbox` is the tail listed for `id`, not one that replaced it.
fn listed(tails: &HashMap<SessionId, Tail>, id: &SessionId, inbox: &mpsc::UnboundedSender<Notice>) -> bool {
    tails.get(id).is_some_and(|t| t.inbox.same_channel(inbox))
}

/// Hand each notice to its session's tail here.
async fn dispatch(mut rx: broadcast::Receiver<Notice>, tails: Weak<Mutex<HashMap<SessionId, Tail>>>) {
    loop {
        let notice = rx.recv().await;
        let Some(tails) = tails.upgrade() else { return };
        let tails = tails.lock();
        match &notice {
            Ok(n @ (Notice::Appended { session: id, .. } | Notice::Missed(Some(id)))) => {
                tails.get(id).iter().for_each(|t| drop(t.inbox.send(n.clone())));
            }
            // Notices were missed: every tail reads what it missed.
            Ok(Notice::Missed(None)) | Err(RecvError::Lagged(_)) => {
                tails.values().for_each(|t| drop(t.inbox.send(Notice::Missed(None))));
            }
            Err(RecvError::Closed) => return,
        }
    }
}

/// One listener on a session's events; the session's tail goes when its
/// last listener does.
#[derive(Debug)]
pub struct Subscription {
    rx: broadcast::Receiver<Event>,
    /// Keeps the tail running while this listener is.
    inbox: mpsc::UnboundedSender<Notice>,
    tails: Tails,
    id: SessionId,
}

impl Subscription {
    /// The next event; an error ends the stream (archived, deleted, or fell behind).
    pub async fn recv(&mut self) -> Result<Event, RecvError> {
        self.rx.recv().await
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        let mut tails = self.tails.lock();
        // This receiver is still counted while it drops.
        let last = listed(&tails, &self.id, &self.inbox)
            && tails.get(&self.id).is_some_and(|t| t.tx.receiver_count() <= 1);
        if last {
            // With the listed sender gone too, the tail's inbox closes and it stops.
            tails.remove(&self.id);
        }
    }
}
