//! A replica's Valkey connections, against the test Valkeys (`AGENTD_VALKEY_URL` standalone,
//! `AGENTD_VALKEY_CLUSTER_URL` a cluster); skipped without them. A plain probe connection lists
//! the clients that connected after it, so the tests take turns. One test waits out a trim interval
//! (65 s): trims run once a minute and have no hook to run sooner, and the test counts the connections
//! opened and the trims run across one.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Utc};
use engine::model::budget::NativeModelBudget;
use redis::aio::MultiplexedConnection;
use sessions::live::{LiveItem, NativeLiveStreams, Notice};
use sessions::signals::{NativeSignals, Signal};
use sessions::types::SessionId;
use shared::ports::changes::{Change, ChangeHandler, NativeChangeHandler, Source};
use shared::ports::fire::{Claimed, Fire, FireError, FireRegistry, NativeFireClaims, Outcome};
use shared::{BackendError, WorkspaceId};
use signals_valkey::{Valkey, ValkeyBudget, ValkeyChanges, ValkeyLive, ValkeySignals};
use tokio::sync::Mutex;
use tokio::sync::broadcast::{self, error::RecvError};

/// One test at a time: each counts every client that connected after its probe.
static TURN: Mutex<()> = Mutex::const_new(());

/// What a replica holds: five blocking readers, one shared connection, two subscriptions.
const HELD: usize = 8;
/// The tables a replica reads the changes of, as `backends/feed.rs` wires them.
const READ: [&str; 4] = ["schedule_outbox", "webhook_deliveries", "session_events", "sessions"];
/// Tracked tables no handler reads.
const UNREAD: [&str; 2] = ["agents", "vaults"];
/// The streams trimmed: Debezium's heartbeats, the read tables, the fires, the unread tables
/// and the delete messages.
const TRIMMED: u64 = 1 + READ.len() as u64 + 1 + UNREAD.len() as u64 + 1;
/// Longer than the trim interval (60 s), so every trim runs once in it.
const TRIM_WINDOW: Duration = Duration::from_secs(65);

/// The test Valkeys, each with whether it is a cluster.
fn valkeys() -> Vec<(String, bool)> {
    let var = |name: &str| std::env::var(name).ok();
    [(var("AGENTD_VALKEY_URL"), false), (var("AGENTD_VALKEY_CLUSTER_URL"), true)]
        .into_iter()
        .filter_map(|(url, cluster)| Some((url?, cluster)))
        .collect()
}

/// A plain connection to the Valkey at `url`, a cluster's seed node, which sees its clients.
struct Probe {
    conn: MultiplexedConnection,
    id: u64,
}

impl Probe {
    async fn new(url: &str) -> Self {
        let mut conn = redis::Client::open(url).unwrap().get_multiplexed_async_connection().await.unwrap();
        let id = redis::cmd("CLIENT").arg("ID").query_async(&mut conn).await.unwrap();
        Self { conn, id }
    }

    /// The ids of the clients connected after the probe.
    async fn since(&mut self) -> Vec<u64> {
        let list: String = redis::cmd("CLIENT").arg("LIST").query_async(&mut self.conn).await.unwrap();
        let ids = list.lines().filter_map(|l| l.strip_prefix("id=")?.split(' ').next()?.parse().ok());
        ids.filter(|id| *id > self.id).collect()
    }

    /// Until exactly `n` clients connected after the probe, or 15 s.
    async fn holds(&mut self, n: usize, valkey: &str) {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        loop {
            let held = self.since().await.len();
            if held == n {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "{valkey}: {held} connections, not {n}");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// `field` of the `INFO` section `section`: `name:value` lines.
    async fn info(&mut self, section: &str, field: &str) -> Option<String> {
        let info: String = redis::cmd("INFO").arg(section).query_async(&mut self.conn).await.unwrap();
        info.lines().find_map(|l| Some(l.strip_prefix(field)?.strip_prefix(':')?.trim().to_owned()))
    }

    async fn connections_received(&mut self) -> u64 {
        self.info("stats", "total_connections_received").await.unwrap().parse().unwrap()
    }

    /// How many times `command` ran, 0 before its first.
    async fn calls(&mut self, command: &str) -> u64 {
        let stat = self.info("commandstats", &format!("cmdstat_{command}")).await;
        stat.and_then(|s| s.strip_prefix("calls=")?.split(',').next()?.parse().ok()).unwrap_or(0)
    }

    /// Drop every client connected after the probe.
    async fn kill_since(&mut self) {
        for id in self.since().await {
            let _: redis::Value =
                redis::cmd("CLIENT").arg("KILL").arg("ID").arg(id).query_async(&mut self.conn).await.unwrap();
        }
    }
}

/// Handles every change of its table.
struct Reads(&'static str);

impl NativeChangeHandler for Reads {
    fn source(&self) -> Source {
        Source::Table(self.0.into())
    }

    async fn handle(&self, _: &Change) -> Result<(), BackendError> {
        Ok(())
    }
}

/// Takes every fire and has none due.
struct NoFires;

impl NativeFireClaims for NoFires {
    async fn enqueue(&self, fires: &[Fire]) -> Result<usize, FireError> {
        Ok(fires.len())
    }
    async fn claim_due(&self, _: usize) -> Result<Vec<Claimed>, FireError> {
        Ok(vec![])
    }
    async fn finish(&self, _: &Claimed, _: Outcome) -> Result<bool, FireError> {
        Ok(true)
    }
    async fn retry(&self, _: &Claimed, _: DateTime<Utc>) -> Result<bool, FireError> {
        Ok(true)
    }
}

/// What a replica opens on Valkey with the Valkey Streams feed, kept open while it lives.
struct Replica {
    live: ValkeyLive,
    signals: ValkeySignals,
    budget: ValkeyBudget,
    _readers: Vec<tokio::task::JoinHandle<()>>,
}

fn boot(valkey: &Valkey) -> Replica {
    let live = ValkeyLive::connect(valkey).unwrap();
    let feed = ValkeyChanges::new(valkey, &format!("agentd-conn-{}", uuid::Uuid::new_v4()), "conn-test");
    let mut readers = feed.spawn(READ.map(|t| Arc::new(Reads(t)) as Arc<dyn ChangeHandler>).to_vec());
    feed.trim_unread(&UNREAD.map(String::from));
    readers.push(feed.spawn_fires(Arc::new(FireRegistry::new(Arc::new(NoFires)))));
    let signals = ValkeySignals::connect(valkey).unwrap();
    let budget = ValkeyBudget::connect(valkey, Some(1_000_000), None).unwrap();
    Replica { live, signals, budget, _readers: readers }
}

#[tokio::test]
async fn a_replica_holds_eight_connections_and_a_trim_opens_none() {
    let _turn = TURN.lock().await;
    let mut booted = Vec::new();
    for (url, cluster) in valkeys() {
        let mut probe = Probe::new(&url).await;
        let replica = boot(&Valkey::open(&url, cluster).unwrap());
        probe.holds(HELD, &url).await;
        booted.push((url, probe, replica));
    }
    let mut before = Vec::new();
    for (_, probe, _) in &mut booted {
        before.push((probe.connections_received().await, probe.calls("exists").await));
    }
    tokio::time::sleep(TRIM_WINDOW).await;
    for ((url, probe, _), (received, trims)) in booted.iter_mut().zip(before) {
        assert_eq!(probe.connections_received().await - received, 0, "{url}: a connection was opened");
        assert_eq!(probe.calls("exists").await - trims, TRIMMED, "{url}: one trim per stream");
        assert_eq!(probe.since().await.len(), HELD, "{url}");
    }
}

/// Append to `session`'s live stream; whether `notices` hears it within 500 ms.
async fn appended(
    live: &ValkeyLive,
    notices: &mut broadcast::Receiver<Notice>,
    ws: &WorkspaceId,
    session: &SessionId,
) -> bool {
    if live.append(ws, session, &[LiveItem::Archived]).await.is_err() {
        return false;
    }
    let heard = async {
        loop {
            match notices.recv().await {
                Ok(Notice::Appended { session: s, .. }) if s == *session => return true,
                Err(RecvError::Closed) => return false,
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_millis(500), heard).await.unwrap_or(false)
}

#[tokio::test]
async fn with_its_connections_dropped_a_replica_reconnects_and_resubscribes() {
    let _turn = TURN.lock().await;
    for (url, cluster) in valkeys() {
        let mut probe = Probe::new(&url).await;
        let replica = boot(&Valkey::open(&url, cluster).unwrap());
        let (ws, session) = (WorkspaceId::new("wrkspc_conn"), SessionId::generate());
        let (mut notices, mut heard) = (replica.live.notices(), replica.signals.subscribe());
        replica.live.listen(&ws, &session).await.unwrap();
        probe.holds(HELD, &url).await;
        probe.kill_since().await;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let until =
            |what: &str| assert!(tokio::time::Instant::now() < deadline, "{url}: {what} did not recover");
        let signal = Signal { workspace: ws.clone(), session: session.clone() };
        loop {
            let published = replica.signals.publish(&signal).await.is_ok();
            let wait = tokio::time::timeout(Duration::from_millis(200), heard.recv());
            if published && matches!(wait.await, Ok(Ok(_))) {
                break;
            }
            until("the signals subscription");
        }
        while replica.budget.admit("anthropic").await.is_err() {
            until("the shared connection");
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        while !appended(&replica.live, &mut notices, &ws, &session).await {
            until("the live subscription");
        }
        probe.holds(HELD, &url).await;
    }
}
