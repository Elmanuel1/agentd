//! A session's tail on one replica over an in-process live stream and a log
//! that counts its reads: what each entry sends to the session's streams,
//! when a gap is read from the live stream or the log, and when streams end.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::unimplemented,
    clippy::indexing_slicing
)]

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use opentelemetry::KeyValue;
use opentelemetry::metrics::MeterProvider as _;
use opentelemetry_sdk::metrics::data::{AggregatedMetrics, MetricData};
use opentelemetry_sdk::metrics::{InMemoryMetricExporter, PeriodicReader, SdkMeterProvider};
use parking_lot::Mutex;
use sessions::events::{AgentEvent, Event, EventId, EventPayload, SessionEvent};
use sessions::live::{LiveEntry, LiveItem, LiveStreams, Mark, NativeLiveStreams, Notice, new_epoch, whole};
use sessions::signals::LocalSignals;
use sessions::store::{
    AnswerCheck, DatabaseLoad, EventFilter, NativeSessionEventLog, NativeSessionEventReads,
    NativeSessionReplace, NativeSessionsStore, SessionFilter, StoreError, Wake,
};
use sessions::{NativeSessionDeps, SessionId, SessionsService, Streams, Subscription};
use shared::limits::ModelCatalog;
use shared::{ApiError, AuthContext, BackendError, ErrorType, OrgId, Pagination, Timestamp, WorkspaceId};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

/// The log as a fill reads it: each scripted page in turn, then empty pages.
/// Any other read fails the test: an open stream reads no event.
#[derive(Default)]
struct Filled {
    pages: Mutex<VecDeque<Result<Vec<Event>, StoreError>>>,
    asked: Mutex<Vec<(Timestamp, usize, usize)>>,
}

impl sessions::store::NativeEngineReads for Filled {}

impl NativeSessionEventReads for Filled {
    async fn events(&self, _: &WorkspaceId, _: &SessionId) -> Result<Vec<Event>, StoreError> {
        unimplemented!()
    }
    async fn unprocessed_events(&self, _: &WorkspaceId, _: &SessionId) -> Result<Vec<Event>, StoreError> {
        unimplemented!()
    }
    async fn events_page(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &EventFilter,
        _: &Pagination,
    ) -> Result<Vec<Event>, StoreError> {
        unimplemented!()
    }
    async fn processed_since(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        since: Timestamp,
        skip: usize,
        limit: usize,
    ) -> Result<Vec<Event>, StoreError> {
        self.asked.lock().push((since, skip, limit));
        self.pages.lock().pop_front().unwrap_or(Ok(Vec::new()))
    }
}

impl NativeSessionEventLog for Filled {
    async fn append_events(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &[Event],
        _: Wake,
    ) -> Result<(), StoreError> {
        unimplemented!()
    }
    async fn update_processed_at(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &[EventId],
        _: Timestamp,
    ) -> Result<Vec<Event>, StoreError> {
        unimplemented!()
    }
    async fn append_answers(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        _: &[EventId],
        _: &[Event],
        _: &AnswerCheck<'_>,
        _: Wake,
    ) -> Result<Result<(), ApiError>, StoreError> {
        unimplemented!()
    }
    async fn delete_events_of(&self, _: &[(WorkspaceId, SessionId)]) -> Result<(), StoreError> {
        unimplemented!()
    }
}

/// One session as each read finds it: a test archives it, deletes it, fails
/// its reads, or changes it after the next read.
struct OneSession {
    now: Mutex<Result<sessions::Session, StoreError>>,
    then: Mutex<Option<Result<sessions::Session, StoreError>>>,
}

impl NativeSessionReplace for OneSession {
    async fn replace(
        &self,
        _: &WorkspaceId,
        _: &sessions::Session,
        _: sessions::Session,
        _: &[webhooks::Delivery],
    ) -> Result<(), StoreError> {
        unimplemented!()
    }
}

impl NativeSessionsStore for OneSession {
    async fn insert(&self, _: &WorkspaceId, _: sessions::Session, _: &[Event]) -> Result<(), StoreError> {
        unimplemented!()
    }
    async fn get(&self, _: &WorkspaceId, _: &SessionId) -> Result<sessions::Session, StoreError> {
        let mut now = self.now.lock();
        let read = now.clone();
        if let Some(then) = self.then.lock().take() {
            *now = then;
        }
        read
    }
    async fn delete(&self, _: &WorkspaceId, _: &SessionId) -> Result<sessions::Session, StoreError> {
        unimplemented!()
    }
    async fn list(
        &self,
        _: &WorkspaceId,
        _: &SessionFilter,
        _: &Pagination,
    ) -> Result<Vec<sessions::Session>, StoreError> {
        unimplemented!()
    }
}

struct NoDeps;

impl NativeSessionDeps for NoDeps {
    async fn resolve_agent(
        &self,
        _: &AuthContext,
        _: &str,
        _: Option<u64>,
    ) -> Result<agents::AgentSnapshot, ApiError> {
        unimplemented!()
    }
    async fn resolve_environment(&self, _: &AuthContext, _: &str) -> Result<serde_json::Value, ApiError> {
        unimplemented!()
    }
    async fn check_vaults(&self, _: &AuthContext, _: &[String]) -> Result<(), ApiError> {
        unimplemented!()
    }
    async fn check_user_profile(&self, _: &AuthContext, _: &str) -> Result<(), ApiError> {
        unimplemented!()
    }
}

struct Quiet;

impl DatabaseLoad for Quiet {
    fn overloaded(&self) -> bool {
        false
    }
}

/// The rig's one session's live stream: a test appends to it unheard, trims
/// it or expires it; `listen` fails while `deaf` is set, `mark` and `history`
/// while `down` is; it counts the tails listening; a history read counts itself in
/// `reading`, then waits while a test holds `held`, returning what it read first.
struct TestLive {
    kept: Mutex<Option<Kept>>,
    notices: broadcast::Sender<Notice>,
    deaf: AtomicBool,
    down: AtomicBool,
    listening: Mutex<i64>,
    held: tokio::sync::RwLock<()>,
    reading: AtomicUsize,
}

struct Kept {
    epoch: String,
    top: u64,
    entries: VecDeque<LiveEntry>,
}

impl Default for TestLive {
    fn default() -> Self {
        Self {
            kept: Mutex::default(),
            notices: broadcast::channel(64).0,
            deaf: AtomicBool::default(),
            down: AtomicBool::default(),
            listening: Mutex::default(),
            held: tokio::sync::RwLock::default(),
            reading: AtomicUsize::default(),
        }
    }
}

impl TestLive {
    fn keep(&self, id: &SessionId, items: &[LiveItem]) -> Notice {
        let mut kept = self.kept.lock();
        let kept = kept.get_or_insert_with(|| Kept { epoch: new_epoch(), top: 0, entries: VecDeque::new() });
        let mut added = Vec::new();
        for item in items {
            kept.top += 1;
            added.push(LiveEntry { n: kept.top, item: item.clone() });
        }
        kept.entries.extend(added.iter().cloned());
        Notice::Appended { session: id.clone(), epoch: kept.epoch.clone(), entries: added.into() }
    }

    /// Keep only the latest `n` entries, as a trimmed key.
    fn trim(&self, n: usize) {
        if let Some(kept) = self.kept.lock().as_mut() {
            let drop = kept.entries.len().saturating_sub(n);
            kept.entries.drain(..drop);
        }
    }
}

impl NativeLiveStreams for TestLive {
    async fn append(&self, _: &WorkspaceId, id: &SessionId, items: &[LiveItem]) -> Result<(), BackendError> {
        let notice = self.keep(id, items);
        let _ = self.notices.send(notice);
        Ok(())
    }
    async fn listen(&self, _: &WorkspaceId, _: &SessionId) -> Result<(), BackendError> {
        if self.deaf.load(Ordering::SeqCst) {
            return Err(BackendError::new(std::io::Error::other("deaf")));
        }
        *self.listening.lock() += 1;
        Ok(())
    }
    fn unlisten(&self, _: &WorkspaceId, _: &SessionId) {
        *self.listening.lock() -= 1;
    }
    async fn mark(&self, _: &WorkspaceId, _: &SessionId) -> Result<Option<Mark>, BackendError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(BackendError::new(std::io::Error::other("down")));
        }
        Ok(self.kept.lock().as_ref().map(|k| Mark { epoch: k.epoch.clone(), top: k.top }))
    }
    async fn history(
        &self,
        _: &WorkspaceId,
        _: &SessionId,
        epoch: &str,
        after: u64,
    ) -> Result<Option<Vec<LiveEntry>>, BackendError> {
        if self.down.load(Ordering::SeqCst) {
            return Err(BackendError::new(std::io::Error::other("down")));
        }
        let read = {
            let kept = self.kept.lock();
            let Some(kept) = kept.as_ref().filter(|k| k.epoch == epoch) else { return Ok(None) };
            whole(kept.entries.iter().filter(|e| e.n > after).cloned().collect(), after)
        };
        self.reading.fetch_add(1, Ordering::SeqCst);
        drop(self.held.read().await);
        Ok(read)
    }
    fn notices(&self) -> broadcast::Receiver<Notice> {
        self.notices.subscribe()
    }
}

struct Rig {
    log: Arc<Filled>,
    store: Arc<OneSession>,
    live: Arc<TestLive>,
    session: sessions::Session,
    ctx: AuthContext,
    service: SessionsService,
    meters: SdkMeterProvider,
    metric_out: InMemoryMetricExporter,
}

fn rig(archived: bool) -> Rig {
    let mut session: sessions::Session =
        serde_json::from_str(include_str!("../../../../conformance/fixtures/session.create.json")).unwrap();
    session.archived_at = archived.then(Timestamp::now);
    let (log, test_live) = (Arc::new(Filled::default()), Arc::new(TestLive::default()));
    let store = Arc::new(OneSession { now: Mutex::new(Ok(session.clone())), then: Mutex::default() });
    let metric_out = InMemoryMetricExporter::default();
    let meters =
        SdkMeterProvider::builder().with_reader(PeriodicReader::builder(metric_out.clone()).build()).build();
    let live: Arc<dyn LiveStreams> = test_live.clone();
    let streams =
        Streams::new(live, Arc::new(LocalSignals::default()), Arc::new(Quiet), &meters.meter("test"));
    let service = SessionsService::new(store.clone(), log.clone(), Arc::new(NoDeps), ModelCatalog::default())
        .with_streams(streams);
    let ctx = AuthContext {
        org: OrgId::new("org_t"),
        workspace: WorkspaceId::new("wrkspc_t"),
        api_key_id: "k".into(),
    };
    Rig { log, store, live: test_live, session, ctx, service, meters, metric_out }
}

impl Rig {
    async fn subscribe(&self) -> Subscription {
        self.service.subscribe(&self.ctx, self.session.id.as_str(), None).await.unwrap()
    }

    /// Append as the change feed does.
    async fn append(&self, items: &[LiveItem]) {
        NativeLiveStreams::append(self.live.as_ref(), &self.ctx.workspace, &self.session.id, items)
            .await
            .unwrap();
    }

    /// Append as the change feed does, the push lost on the way here.
    fn unheard(&self, items: &[LiveItem]) {
        self.live.keep(&self.session.id, items);
    }

    /// Archive the session in the store, before the change feed appends its archived end.
    fn archive(&self) {
        *self.store.now.lock() = Ok(self.archived());
    }

    fn archived(&self) -> sessions::Session {
        sessions::Session { archived_at: Some(Timestamp::now()), ..self.session.clone() }
    }

    fn expire(&self) {
        *self.live.kept.lock() = None;
    }

    /// The fills counted from `source`.
    fn fills(&self, source: &str) -> u64 {
        self.meters.force_flush().unwrap();
        let all = self.metric_out.get_finished_metrics().unwrap();
        let metrics = all.last().into_iter().flat_map(|rm| rm.scope_metrics()).flat_map(|s| s.metrics());
        metrics
            .filter(|m| m.name() == "agentd.stream.fills")
            .filter_map(|m| match m.data() {
                AggregatedMetrics::U64(MetricData::Sum(sum)) => Some(
                    sum.data_points()
                        .filter(|p| {
                            p.attributes().any(|kv| kv == &KeyValue::new("source", source.to_owned()))
                        })
                        .map(|p| p.value())
                        .sum::<u64>(),
                ),
                _ => None,
            })
            .sum()
    }

    /// The delivery lags recorded.
    fn lags(&self) -> u64 {
        self.meters.force_flush().unwrap();
        let all = self.metric_out.get_finished_metrics().unwrap();
        let metrics = all.last().into_iter().flat_map(|rm| rm.scope_metrics()).flat_map(|s| s.metrics());
        metrics
            .filter(|m| m.name() == "agentd.stream.delivery_lag")
            .filter_map(|m| match m.data() {
                AggregatedMetrics::F64(MetricData::Histogram(h)) => {
                    Some(h.data_points().map(|p| p.count()).sum::<u64>())
                }
                _ => None,
            })
            .sum()
    }

    /// Until no tail listens, or 2 s.
    async fn stopped_listening(&self) -> bool {
        let deadline = tokio::time::Instant::now() + SOON;
        while *self.live.listening.lock() != 0 {
            if tokio::time::Instant::now() > deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        true
    }
}

const SOON: Duration = Duration::from_secs(2);

async fn next(sub: &mut Subscription) -> Result<Event, RecvError> {
    tokio::time::timeout(SOON, sub.recv()).await.expect("an event or the end in time")
}

/// The next event, within the tail's first retry after a failed read.
async fn retried(sub: &mut Subscription) -> Result<Event, RecvError> {
    tokio::time::timeout(Duration::from_secs(4), sub.recv()).await.expect("read again in time")
}

async fn quiet(sub: &mut Subscription) -> bool {
    tokio::time::timeout(Duration::from_millis(300), sub.recv()).await.is_err()
}

fn agent() -> Event {
    let e = Event::new(EventPayload::Agent(AgentEvent::Message { content: vec![] }));
    Event { processed_at: Some(Timestamp::now()), ..e }
}

fn entry(e: &Event) -> LiveItem {
    LiveItem::Event { event: Box::new(e.clone()), committed_at: Timestamp::now() }
}

#[tokio::test]
async fn an_entry_reaches_every_stream_of_its_session_in_order_with_no_log_read() {
    // LS-4
    let rig = rig(false);
    let (mut a, mut b) = (rig.subscribe().await, rig.subscribe().await);
    let (one, two, three) = (agent(), agent(), agent());
    rig.append(&[entry(&one), entry(&two)]).await;
    rig.append(&[entry(&three)]).await;
    for sub in [&mut a, &mut b] {
        for e in [&one, &two, &three] {
            assert_eq!(&next(sub).await.unwrap(), e);
        }
    }
    assert!(rig.log.asked.lock().is_empty(), "no read of the log");
}

#[tokio::test]
async fn a_stream_starts_after_the_latest_entry_with_no_log_read() {
    // LS-5
    let rig = rig(false);
    let (before, after) = (agent(), agent());
    rig.append(&[entry(&before)]).await;
    let mut sub = rig.subscribe().await;
    rig.append(&[entry(&after)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), after, "no replay");
    assert!(rig.log.asked.lock().is_empty());
}

#[tokio::test]
async fn a_skipped_number_is_read_from_the_history() {
    // LS-6, LS-11
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (missed, heard) = (agent(), agent());
    rig.unheard(&[entry(&missed)]);
    rig.append(&[entry(&heard)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), missed);
    assert_eq!(next(&mut sub).await.unwrap(), heard);
    assert_eq!(rig.fills("history"), 1);
    assert!(rig.log.asked.lock().is_empty());
}

#[tokio::test]
async fn a_reconnect_reads_the_history() {
    // LS-6
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (first, missed) = (agent(), agent());
    rig.append(&[entry(&first)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), first);
    rig.unheard(&[entry(&missed)]);
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert_eq!(next(&mut sub).await.unwrap(), missed);
}

#[tokio::test]
async fn a_trimmed_history_fills_from_the_log_each_event_once() {
    // LS-7, LS-10, LS-11
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (one, two, three, four) = (agent(), agent(), agent(), agent());
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.unheard(&[entry(&two), entry(&three)]);
    rig.live.trim(1);
    rig.log.pages.lock().push_back(Ok(vec![one.clone(), two.clone(), three.clone(), four.clone()]));
    rig.append(&[entry(&four)]).await;
    for e in [&two, &three, &four] {
        assert_eq!(&next(&mut sub).await.unwrap(), e);
    }
    assert!(quiet(&mut sub).await, "each event once");
    let since = one.processed_at.unwrap().earlier_by(Duration::from_secs(5));
    assert_eq!(*rig.log.asked.lock(), [(since, 0, 1000)], "since 5 s before the last one sent");
    assert_eq!(rig.fills("postgres"), 1);
}

#[tokio::test]
async fn a_new_epoch_fills_from_the_log() {
    // LS-7
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (one, two) = (agent(), agent());
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    rig.log.pages.lock().push_back(Ok(vec![one.clone(), two.clone()]));
    rig.append(&[entry(&two)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), two);
    assert!(quiet(&mut sub).await);
    assert_eq!(rig.fills("postgres"), 1);
}

#[tokio::test]
async fn a_repeated_entry_is_sent_once() {
    // LS-10: the feed delivers at least once.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let e = agent();
    rig.append(&[entry(&e)]).await;
    rig.append(&[entry(&e)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), e);
    assert!(quiet(&mut sub).await);
}

#[tokio::test]
async fn archiving_ends_a_stream_opened_before_it_and_not_one_opened_after() {
    // LS-8
    let rig_open = rig(false);
    let mut sub = rig_open.subscribe().await;
    let last = agent();
    rig_open.log.pages.lock().push_back(Ok(vec![last.clone()]));
    rig_open.append(&[LiveItem::Archived]).await;
    assert_eq!(next(&mut sub).await.unwrap(), last, "the log's last events, then the end");
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
    assert!(rig_open.stopped_listening().await);

    let rig_archived = rig(true);
    let mut sub = rig_archived.subscribe().await;
    let e = agent();
    rig_archived.append(&[LiveItem::Archived, entry(&e)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), e, "still open after the archived end");
}

#[tokio::test]
async fn an_archived_end_in_a_new_epoch_fills_from_the_log_then_ends() {
    // LS-7, LS-8
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (one, last) = (agent(), agent());
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    rig.log.pages.lock().push_back(Ok(vec![one.clone(), last.clone()]));
    rig.append(&[LiveItem::Archived]).await;
    assert_eq!(next(&mut sub).await.unwrap(), last);
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn an_archived_end_in_a_new_epoch_leaves_a_stream_opened_after_the_archive_open() {
    // LS-7, LS-8
    let rig = rig(true);
    let mut sub = rig.subscribe().await;
    let (one, two) = (agent(), agent());
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    rig.log.pages.lock().push_back(Ok(vec![two.clone()]));
    rig.append(&[LiveItem::Archived, entry(&two)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), two);
    assert!(quiet(&mut sub).await, "still open");
}

#[tokio::test]
async fn a_deleted_end_in_a_new_epoch_fills_from_the_log_then_sends_session_deleted() {
    // LS-7, LS-9
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (one, last) = (agent(), agent());
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    rig.log.pages.lock().push_back(Ok(vec![one.clone(), last.clone()]));
    rig.append(&[LiveItem::Deleted]).await;
    assert_eq!(next(&mut sub).await.unwrap(), last);
    let end = next(&mut sub).await.unwrap();
    assert!(matches!(end.payload, EventPayload::Session(SessionEvent::Deleted {})));
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_tail_past_its_held_notices_reads_what_it_missed() {
    // LS-6: a tail held up in a history read keeps 64 notices and drops the rest.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let first = agent();
    rig.append(&[entry(&first)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), first);
    let held = rig.live.held.write().await;
    let (skipped, gap) = (agent(), agent());
    rig.unheard(&[entry(&skipped)]);
    rig.append(&[entry(&gap)]).await;
    while rig.live.reading.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }
    let later: Vec<Event> = (0..80).map(|_| agent()).collect();
    for e in &later {
        rig.append(&[entry(e)]).await;
        tokio::task::yield_now().await;
    }
    drop(held);
    for e in [&skipped, &gap].into_iter().chain(&later) {
        assert_eq!(&next(&mut sub).await.unwrap(), e);
    }
    assert!(quiet(&mut sub).await);
}

#[tokio::test]
async fn a_deleted_end_sends_session_deleted_and_ends_the_stream() {
    // LS-9
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    rig.append(&[LiveItem::Deleted]).await;
    let last = next(&mut sub).await.unwrap();
    assert!(matches!(last.payload, EventPayload::Session(SessionEvent::Deleted {})));
    assert!(last.processed_at.is_some());
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_session_gone_during_a_fill_ends_its_streams_with_session_deleted() {
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    rig.log.pages.lock().push_back(Err(StoreError::NotFound));
    rig.append(&[entry(&agent())]).await;
    let last = next(&mut sub).await.unwrap();
    assert!(matches!(last.payload, EventPayload::Session(SessionEvent::Deleted {})));
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_second_stream_of_a_session_shares_its_tail_until_both_leave() {
    let rig = rig(false);
    let (mut a, mut b) = (rig.subscribe().await, rig.subscribe().await);
    assert_eq!(*rig.live.listening.lock(), 1, "one tail listens for both");
    let (one, two) = (agent(), agent());
    rig.append(&[entry(&one)]).await;
    assert_eq!((next(&mut a).await.unwrap(), next(&mut b).await.unwrap()), (one.clone(), one));
    drop(a);
    rig.append(&[entry(&two)]).await;
    assert_eq!(next(&mut b).await.unwrap(), two, "the tail stays while one stream is open");
    drop(b);
    assert!(rig.stopped_listening().await, "the tail went with its last stream");
}

#[tokio::test]
async fn a_failed_mark_refuses_the_stream_and_the_next_one_starts_its_own_tail() {
    let rig = rig(false);
    rig.live.down.store(true, Ordering::SeqCst);
    let err = rig.service.subscribe(&rig.ctx, rig.session.id.as_str(), None).await.unwrap_err();
    assert_eq!((err.status, err.error_type, err.message.as_str()), (500, ErrorType::Api, "down"));
    assert_eq!(*rig.live.listening.lock(), 0, "the refused stream stopped listening");
    rig.live.down.store(false, Ordering::SeqCst);
    let mut sub = rig.subscribe().await;
    let e = agent();
    rig.append(&[entry(&e)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), e);
}

#[tokio::test]
async fn a_sent_event_records_its_delivery_lag() {
    // LS-13
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let e = agent();
    rig.append(&[entry(&e)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), e);
    assert_eq!(rig.lags(), 1);
}

fn store_down() -> StoreError {
    StoreError::Backend(BackendError::new(std::io::Error::other("down")))
}

#[tokio::test]
async fn a_failed_fill_is_read_again_with_no_notice() {
    // LS-7: an idle session sends no notice, so the tail tries again on its own.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    let last = agent();
    rig.log.pages.lock().extend([Err(store_down()), Ok(vec![last.clone()])]);
    rig.append(&[entry(&last)]).await;
    assert_eq!(retried(&mut sub).await.unwrap(), last);
    assert_eq!(rig.log.asked.lock().len(), 2);
}

#[tokio::test]
async fn an_archived_stream_ends_once_its_failed_fill_is_read_again() {
    // LS-8
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let last = agent();
    rig.log.pages.lock().extend([Err(store_down()), Ok(vec![last.clone()])]);
    rig.append(&[LiveItem::Archived]).await;
    assert_eq!(retried(&mut sub).await.unwrap(), last);
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_first_fill_reads_from_5_s_before_the_stream_opened() {
    // LS-7: the writer's clock may run behind the reader's.
    let rig = rig(false);
    rig.append(&[entry(&agent())]).await;
    let opened = Timestamp::now();
    let mut sub = rig.subscribe().await;
    rig.expire();
    let e = agent();
    rig.log.pages.lock().push_back(Ok(vec![e.clone()]));
    rig.append(&[entry(&e)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), e);
    let (since, ..) = rig.log.asked.lock()[0];
    assert!(since >= opened.earlier_by(Duration::from_secs(5)), "{since:?}");
    assert!(since <= Timestamp::now().earlier_by(Duration::from_secs(5)), "{since:?}");
}

#[tokio::test]
async fn an_event_a_fill_reads_again_after_a_thousand_others_is_sent_once() {
    // LS-10: sent ids are kept for the fill's margin, however many.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let many: Vec<Event> = (0..1001).map(|_| agent()).collect();
    for e in &many {
        rig.append(&[entry(e)]).await;
        assert_eq!(&next(&mut sub).await.unwrap(), e);
    }
    rig.expire();
    let last = agent();
    rig.log.pages.lock().push_back(Ok(many.iter().cloned().chain([last.clone()]).collect()));
    rig.append(&[entry(&last)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), last);
    assert!(quiet(&mut sub).await);
}

#[tokio::test]
async fn a_fill_reads_the_next_page_after_a_full_one() {
    // LS-7: pages of 1000.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    let (full, last): (Vec<Event>, Event) = ((0..1000).map(|_| agent()).collect(), agent());
    rig.log.pages.lock().extend([Ok(full.clone()), Ok(vec![last.clone()])]);
    rig.append(&[entry(&last)]).await;
    for e in full.iter().chain([&last]) {
        assert_eq!(&next(&mut sub).await.unwrap(), e);
    }
    let since = one.processed_at.unwrap().earlier_by(Duration::from_secs(5));
    assert_eq!(*rig.log.asked.lock(), [(since, 0, 1000), (since, 1000, 1000)]);
}

#[tokio::test]
async fn a_catch_up_before_any_entry_reads_the_log() {
    // LS-7: with no position, the epoch the tail sees may not be its first.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let missed = agent();
    rig.unheard(&[entry(&missed)]);
    rig.log.pages.lock().push_back(Ok(vec![missed.clone()]));
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert_eq!(next(&mut sub).await.unwrap(), missed);
    assert_eq!(rig.fills("postgres"), 1);
}

#[tokio::test]
async fn a_failed_listen_refuses_the_stream_and_the_next_one_starts_its_own_tail() {
    let rig = rig(false);
    rig.live.deaf.store(true, Ordering::SeqCst);
    let err = rig.service.subscribe(&rig.ctx, rig.session.id.as_str(), None).await.unwrap_err();
    assert_eq!((err.status, err.error_type, err.message.as_str()), (500, ErrorType::Api, "deaf"));
    assert_eq!(*rig.live.listening.lock(), 0);
    rig.live.deaf.store(false, Ordering::SeqCst);
    let mut sub = rig.subscribe().await;
    let e = agent();
    rig.append(&[entry(&e)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), e);
}

#[tokio::test]
async fn an_archived_end_whose_retried_fill_finds_the_session_gone_sends_session_deleted_once() {
    // LS-8, LS-9
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    rig.log.pages.lock().extend([Err(store_down()), Err(StoreError::NotFound)]);
    rig.append(&[LiveItem::Archived]).await;
    let last = retried(&mut sub).await.unwrap();
    assert!(matches!(last.payload, EventPayload::Session(SessionEvent::Deleted {})));
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
    assert_eq!(rig.log.asked.lock().len(), 2, "no read after the session was gone");
}

#[tokio::test]
async fn an_archived_end_in_a_new_epoch_whose_fill_fails_ends_once_the_fill_is_read_again() {
    // LS-7, LS-8
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    let last = agent();
    rig.log.pages.lock().extend([Err(store_down()), Ok(vec![last.clone()])]);
    rig.append(&[LiveItem::Archived]).await;
    while rig.log.asked.lock().is_empty() {
        tokio::task::yield_now().await;
    }
    assert!(quiet(&mut sub).await);
    assert_eq!(rig.log.asked.lock().len(), 1, "read again only after the wait");
    assert_eq!(retried(&mut sub).await.unwrap(), last);
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_failed_history_read_is_read_again_with_no_notice() {
    // LS-6
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.live.down.store(true, Ordering::SeqCst);
    let missed = agent();
    rig.unheard(&[entry(&missed)]);
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert!(quiet(&mut sub).await);
    rig.live.down.store(false, Ordering::SeqCst);
    assert_eq!(retried(&mut sub).await.unwrap(), missed);
    assert!(rig.log.asked.lock().is_empty());
}

#[tokio::test]
async fn a_failed_mark_is_read_again_with_no_notice() {
    // LS-7: the stream had no key when it opened, so a catch-up reads the mark, then the log.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    rig.live.down.store(true, Ordering::SeqCst);
    let missed = agent();
    rig.unheard(&[entry(&missed)]);
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert!(quiet(&mut sub).await);
    rig.log.pages.lock().push_back(Ok(vec![missed.clone()]));
    rig.live.down.store(false, Ordering::SeqCst);
    assert_eq!(retried(&mut sub).await.unwrap(), missed);
}

#[tokio::test]
async fn an_archived_stream_whose_fill_keeps_failing_stops_when_its_last_stream_leaves() {
    // LS-8
    let rig = rig(false);
    let sub = rig.subscribe().await;
    rig.log.pages.lock().extend([Err(store_down()), Err(store_down())]);
    rig.append(&[LiveItem::Archived]).await;
    while rig.log.asked.lock().is_empty() {
        tokio::task::yield_now().await;
    }
    drop(sub);
    assert!(rig.stopped_listening().await, "the tail stops at its next retry");
    assert_eq!(rig.log.asked.lock().len(), 1, "no read after the last stream left");
}

#[tokio::test]
async fn a_stream_opened_while_an_archived_stream_retries_its_fill_stays_open() {
    // LS-8: a stream opened after the archive ignores it.
    let rig = rig(false);
    let mut before = rig.subscribe().await;
    let last = agent();
    rig.log.pages.lock().extend([Err(store_down()), Ok(vec![last.clone()])]);
    rig.append(&[LiveItem::Archived]).await;
    while rig.log.asked.lock().is_empty() {
        tokio::task::yield_now().await;
    }
    rig.archive();
    let mut after = rig.subscribe().await;
    assert_eq!(retried(&mut before).await.unwrap(), last);
    assert!(matches!(next(&mut before).await, Err(RecvError::Closed)));
    let e = agent();
    rig.append(&[entry(&e)]).await;
    assert_eq!(next(&mut after).await.unwrap(), e, "no replay, and still open");
}

#[tokio::test]
async fn a_stream_opened_after_the_archive_but_before_its_archived_end_arrives_stays_open() {
    // LS-8: the change feed brings the archived end after the archive commits.
    let rig = rig(false);
    let mut before = rig.subscribe().await;
    rig.archive();
    let mut after = rig.subscribe().await;
    assert_eq!(
        *rig.live.listening.lock(),
        2,
        "a tail for the streams that end on the archive, one for the rest"
    );
    rig.append(&[LiveItem::Archived]).await;
    assert!(matches!(next(&mut before).await, Err(RecvError::Closed)));
    let e = agent();
    rig.append(&[entry(&e)]).await;
    assert_eq!(next(&mut after).await.unwrap(), e, "no fill, and still open");
}

#[tokio::test]
async fn an_archived_end_the_live_stream_no_longer_holds_ends_a_stream_opened_before_it() {
    // LS-8: the gap read finds the session archived.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.archive();
    rig.unheard(&[LiveItem::Archived]);
    rig.expire();
    let last = agent();
    rig.log.pages.lock().push_back(Ok(vec![last.clone()]));
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert_eq!(next(&mut sub).await.unwrap(), last);
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_tail_that_started_with_no_key_reads_a_missed_entry_from_the_log_once_its_key_expired() {
    // LS-6, LS-7
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let missed = agent();
    rig.unheard(&[entry(&missed)]);
    rig.expire();
    rig.log.pages.lock().push_back(Ok(vec![missed.clone()]));
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert_eq!(next(&mut sub).await.unwrap(), missed);
    assert_eq!(rig.fills("postgres"), 1);
}

#[tokio::test]
async fn an_event_processed_long_before_the_stream_opened_is_sent_once() {
    // LS-10: its id is kept from the `since` the next fill reads from.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let old = Event { processed_at: Some(Timestamp::now().earlier_by(Duration::from_secs(10))), ..agent() };
    rig.append(&[entry(&old)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), old);
    rig.expire();
    let last = agent();
    rig.log.pages.lock().push_back(Ok(vec![old.clone(), last.clone()]));
    rig.append(&[entry(&last)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), last);
    assert!(quiet(&mut sub).await);
}

fn store_failing() -> StoreError {
    StoreError::Backend(BackendError::new(std::io::Error::other("store down")))
}

#[tokio::test]
async fn a_catch_up_after_the_key_was_made_again_reads_the_expired_epoch_from_the_log() {
    // LS-7: a tail that started with no key cannot tell its first epoch.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (lost, later, after) = (agent(), agent(), agent());
    rig.unheard(&[entry(&lost)]);
    rig.expire();
    rig.unheard(&[entry(&later)]);
    rig.log.pages.lock().push_back(Ok(vec![lost.clone(), later.clone()]));
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert_eq!(next(&mut sub).await.unwrap(), lost);
    assert_eq!(next(&mut sub).await.unwrap(), later);
    rig.append(&[entry(&after)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), after, "from the new epoch's mark");
}

#[tokio::test]
async fn a_gap_read_that_finds_the_session_gone_sends_session_deleted_once() {
    // LS-9
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    *rig.store.now.lock() = Err(StoreError::NotFound);
    rig.append(&[entry(&agent())]).await;
    let last = next(&mut sub).await.unwrap();
    assert!(matches!(last.payload, EventPayload::Session(SessionEvent::Deleted {})));
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
    assert!(rig.log.asked.lock().is_empty());
}

#[tokio::test]
async fn a_failed_session_read_is_read_again_with_no_notice() {
    // LS-7
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.expire();
    *rig.store.now.lock() = Err(store_failing());
    let two = agent();
    rig.append(&[entry(&two)]).await;
    assert!(quiet(&mut sub).await);
    *rig.store.now.lock() = Ok(rig.session.clone());
    rig.log.pages.lock().push_back(Ok(vec![two.clone()]));
    assert_eq!(retried(&mut sub).await.unwrap(), two);
}

#[tokio::test]
async fn a_new_epoch_on_an_archived_session_ends_a_stream_opened_before_the_archive() {
    // LS-7, LS-8: the new epoch holds no archived end.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let one = agent();
    rig.append(&[entry(&one)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), one);
    rig.archive();
    rig.expire();
    let last = agent();
    rig.log.pages.lock().push_back(Ok(vec![last.clone()]));
    rig.append(&[entry(&last)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), last);
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
    assert_eq!(rig.log.asked.lock().len(), 1, "one read of the log");
}

#[tokio::test]
async fn an_archive_committed_while_a_stream_starts_ends_it() {
    // LS-8: the archived end lies before the tail's mark.
    let rig = rig(false);
    *rig.store.then.lock() = Some(Ok(rig.archived()));
    let last = agent();
    rig.log.pages.lock().push_back(Ok(vec![last.clone()]));
    let mut sub = rig.subscribe().await;
    assert_eq!(next(&mut sub).await.unwrap(), last);
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_delete_committed_while_a_stream_starts_ends_it_with_session_deleted() {
    // LS-9: the deleted end lies before the tail's mark.
    let rig = rig(false);
    *rig.store.then.lock() = Some(Err(StoreError::NotFound));
    let mut sub = rig.subscribe().await;
    let last = next(&mut sub).await.unwrap();
    assert!(matches!(last.payload, EventPayload::Session(SessionEvent::Deleted {})));
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_delete_committed_while_a_stream_on_an_archived_session_starts_ends_it() {
    // LS-9: a tail that ignores the archive still ends on a delete before its mark.
    let rig = rig(true);
    *rig.store.then.lock() = Some(Err(StoreError::NotFound));
    let mut sub = rig.subscribe().await;
    let last = next(&mut sub).await.unwrap();
    assert!(matches!(last.payload, EventPayload::Session(SessionEvent::Deleted {})));
    assert!(matches!(next(&mut sub).await, Err(RecvError::Closed)));
}

#[tokio::test]
async fn a_failed_session_read_at_the_start_refuses_the_stream() {
    let rig = rig(false);
    *rig.store.then.lock() = Some(Err(store_failing()));
    let err = rig.service.subscribe(&rig.ctx, rig.session.id.as_str(), None).await.unwrap_err();
    assert_eq!(err.status, 500);
    assert_eq!(*rig.live.listening.lock(), 0, "the refused stream stopped listening");
}

#[tokio::test]
async fn an_entry_while_a_keyless_tail_s_read_is_pending_reads_the_log() {
    // LS-7: the entry's epoch may not be the tail's first.
    let rig = rig(false);
    let mut sub = rig.subscribe().await;
    let (lost, two) = (agent(), agent());
    rig.unheard(&[entry(&lost)]);
    rig.live.down.store(true, Ordering::SeqCst);
    let _ = rig.live.notices.send(Notice::Missed(None));
    assert!(quiet(&mut sub).await);
    rig.expire();
    rig.live.down.store(false, Ordering::SeqCst);
    rig.log.pages.lock().push_back(Ok(vec![lost.clone(), two.clone()]));
    rig.append(&[entry(&two)]).await;
    assert_eq!(next(&mut sub).await.unwrap(), lost);
    assert_eq!(next(&mut sub).await.unwrap(), two);
    assert!(quiet(&mut sub).await);
    assert_eq!(rig.fills("postgres"), 1);
}
