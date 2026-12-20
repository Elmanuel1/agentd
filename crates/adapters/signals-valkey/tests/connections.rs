//! A replica's Valkey connections, against the test Valkeys (`AGENTD_VALKEY_URL` standalone,
//! `AGENTD_VALKEY_CLUSTER_URL` a cluster); skipped without them. A plain probe connection lists the
//! redis-rs clients that connected after it, so the tests take turns. Recovery after a drop is waited
//! for up to 10 s: the subscribers and the stream readers wait 1 s before connecting again, and a
//! cluster backs off between tries at a dropped node.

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
const SUBSCRIPTIONS: usize = 2;
/// The tables a replica reads the changes of, as `backends/feed.rs` wires them.
const READ: [&str; 4] = ["schedule_outbox", "webhook_deliveries", "session_events", "sessions"];
/// Tracked tables no handler reads.
const UNREAD: [&str; 2] = ["agents", "vaults"];
/// How long a dropped connection may take to come back.
const RECOVERY: Duration = Duration::from_secs(10);

/// The test Valkeys, each with whether it is a cluster.
fn valkeys() -> Vec<(String, bool)> {
    let var = |name: &str| std::env::var(name).ok();
    [(var("AGENTD_VALKEY_URL"), false), (var("AGENTD_VALKEY_CLUSTER_URL"), true)]
        .into_iter()
        .filter_map(|(url, cluster)| Some((url?, cluster)))
        .collect()
}

/// A plain connection to the Valkey at `url` that sees its clients: on a cluster, its seed node,
/// which holds every client on a one-node cluster as CI runs.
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

    /// The `CLIENT LIST` lines of the redis-rs clients connected after the probe: agentd's, not a
    /// health check's.
    async fn since(&mut self) -> Vec<String> {
        let list: String = redis::cmd("CLIENT").arg("LIST").query_async(&mut self.conn).await.unwrap();
        list.lines()
            .filter(|l| id(l).is_some_and(|id| id > self.id) && l.contains(" lib-name=redis-rs "))
            .map(String::from)
            .collect()
    }

    /// Until agentd's clients connected after the probe are [`HELD`], [`SUBSCRIPTIONS`] of them
    /// subscribed, or `within`.
    async fn holds(&mut self, within: Duration, valkey: &str) {
        let deadline = tokio::time::Instant::now() + within;
        loop {
            let held = self.since().await;
            if held.len() == HELD && self.subscribed().await == SUBSCRIPTIONS {
                return;
            }
            let wanted = format!("{HELD} connections, {SUBSCRIPTIONS} subscribed");
            assert!(tokio::time::Instant::now() < deadline, "{valkey}: not {wanted}: {held:#?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// The clients connected after the probe that hold a subscription.
    async fn subscribed(&mut self) -> usize {
        let subscribed = |l: &String| {
            l.split(' ').any(|f| matches!(f.split_once('='), Some(("sub" | "ssub", n)) if n != "0"))
        };
        self.since().await.iter().filter(|l| subscribed(l)).count()
    }

    /// Drop every client connected after the probe.
    async fn kill_since(&mut self) {
        for client in self.since().await.iter().filter_map(|l| id(l)) {
            let kill = redis::cmd("CLIENT").arg("KILL").arg("ID").arg(client).clone();
            let _: redis::Value = kill.query_async(&mut self.conn).await.unwrap();
        }
    }
}

/// A `CLIENT LIST` line's client id.
fn id(line: &str) -> Option<u64> {
    line.strip_prefix("id=")?.split(' ').next()?.parse().ok()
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
    let live = ValkeyLive::connect(valkey);
    let feed = ValkeyChanges::new(valkey, &format!("agentd-conn-{}", uuid::Uuid::new_v4()), "conn-test");
    let mut readers = feed.spawn(READ.map(|t| Arc::new(Reads(t)) as Arc<dyn ChangeHandler>).to_vec());
    feed.trim_unread(&UNREAD.map(String::from));
    readers.push(feed.spawn_fires(Arc::new(FireRegistry::new(Arc::new(NoFires)))));
    let signals = ValkeySignals::connect(valkey);
    let budget = ValkeyBudget::connect(valkey, Some(1_000_000), None);
    Replica { live, signals, budget, _readers: readers }
}

#[tokio::test]
async fn a_replica_holds_eight_connections_two_of_them_subscriptions() {
    let _turn = TURN.lock().await;
    for (url, cluster) in valkeys() {
        let mut probe = Probe::new(&url).await;
        let replica = boot(&Valkey::open(&url, cluster).unwrap());
        // A live stream listened to, so the live subscriber holds a channel as the signals one does.
        replica.live.listen(&WorkspaceId::new("wrkspc_conn"), &SessionId::generate()).await.unwrap();
        probe.holds(Duration::from_secs(5), &url).await;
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
        probe.holds(Duration::from_secs(5), &url).await;
        probe.kill_since().await;

        let deadline = tokio::time::Instant::now() + RECOVERY;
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
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        while !appended(&replica.live, &mut notices, &ws, &session).await {
            until("the live subscription");
        }
        probe.holds(RECOVERY, &url).await;
    }
}
