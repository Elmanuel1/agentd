use std::sync::Mutex;

use async_trait::async_trait;
use chrono::DateTime;

use super::*;
use crate::AuthContext;
use crate::ports::fire::{Fire, FireHandler, FireKey, NativeFireClaims};
use crate::ports::{FireTarget, ScheduleSpec, TenantRef};

/// A queue that hands out `due` once, and records each finish and retry;
/// `lost` answers every write as a lease another claim took over.
#[derive(Default)]
struct Queue {
    due: Mutex<Vec<Claimed>>,
    finished: Mutex<Vec<(String, Outcome)>>,
    retried: Mutex<Vec<(String, DateTime<Utc>)>>,
    limits: Mutex<Vec<usize>>,
    lost: bool,
    stalled: bool,
}

impl NativeFireClaims for Queue {
    async fn enqueue(&self, _: &[Fire]) -> Result<usize, FireError> {
        Ok(0)
    }
    async fn claim_due(&self, limit: usize) -> Result<Vec<Claimed>, FireError> {
        self.limits.lock().unwrap().push(limit);
        let mut due = self.due.lock().unwrap();
        let n = due.len().min(limit);
        Ok(due.drain(..n).collect())
    }
    async fn finish(&self, c: &Claimed, outcome: Outcome) -> Result<bool, FireError> {
        self.finished.lock().unwrap().push((c.key.target.clone(), outcome));
        if self.stalled {
            std::future::pending::<()>().await;
        }
        Ok(!self.lost)
    }
    async fn retry(&self, c: &Claimed, at: DateTime<Utc>) -> Result<bool, FireError> {
        self.retried.lock().unwrap().push((c.key.target.clone(), at));
        Ok(!self.lost)
    }
}

/// Handles `deployment` fires: `depl_ok` runs, `depl_error` cannot create its
/// session, `depl_down` fails, `depl_slow` outruns the limit.
struct Handler;

#[async_trait]
impl FireHandler for Handler {
    fn kind(&self) -> &'static str {
        "deployment"
    }
    async fn fire(&self, _: &AuthContext, id: &str, _: DateTime<Utc>) -> Result<Fired, FireError> {
        match id {
            "depl_error" => Ok(Fired::SessionFailed),
            "depl_down" => Err(FireError::Failed("database unavailable".into())),
            "depl_slow" => {
                tokio::time::sleep(RUN_LIMIT + Duration::from_secs(1)).await;
                Ok(Fired::Ran)
            }
            _ => Ok(Fired::Ran),
        }
    }
}

fn claimed(kind: &str, id: &str, cron: &str, scheduled_at: DateTime<Utc>) -> Claimed {
    let spec = ScheduleSpec {
        cron: cron.into(),
        timezone: "UTC".into(),
        target: FireTarget::new(kind, id),
        tenant: TenantRef { org_id: "o".into(), workspace_id: "w".into(), api_key_id: "k".into() },
    };
    let key = FireKey { workspace_id: "w".into(), target: spec.target.key(), scheduled_at };
    Claimed { key, token: 1, spec: Some(spec) }
}

type Reported = Arc<Mutex<Vec<(Ending, Option<Duration>)>>>;

fn worker(queue: Arc<Queue>) -> (FireWorker, Reported) {
    let registry = Arc::new(FireRegistry::new(queue));
    registry.register(Arc::new(Handler)).unwrap();
    let reported: Reported = Arc::default();
    let sink = reported.clone();
    (FireWorker::new(registry, move |ending, lag| sink.lock().unwrap().push((ending, lag))), reported)
}

/// Run every due fire to its ending; how many it started.
async fn run_due(worker: &FireWorker) -> usize {
    let (mut running, mut started) = (JoinSet::new(), 0);
    loop {
        let n = worker.fill(&mut running).await;
        while running.join_next().await.is_some() {}
        started += n;
        if n == 0 {
            return started;
        }
    }
}

/// This hour's occurrence of an hourly schedule: its following one is not due.
fn hourly_now() -> DateTime<Utc> {
    use chrono::DurationRound;
    Utc::now().duration_trunc(chrono::Duration::hours(1)).unwrap()
}

#[tokio::test(start_paused = true)]
async fn each_fire_ends_as_its_run_did() {
    let at = hourly_now();
    let queue = Arc::new(Queue::default());
    let mut unreadable = claimed("deployment", "depl_unreadable", "0 * * * *", at);
    unreadable.spec = None;
    *queue.due.lock().unwrap() = vec![
        claimed("deployment", "depl_ok", "0 * * * *", at),
        claimed("deployment", "depl_error", "0 * * * *", at),
        claimed("deployment", "depl_down", "0 * * * *", at),
        claimed("deployment", "depl_slow", "0 * * * *", at),
        claimed("dream", "drm_nohandler", "0 * * * *", at),
        claimed("deployment", "depl_late", "* * * * *", Utc::now() - chrono::Duration::minutes(5)),
        unreadable,
    ];
    let (worker, reported) = worker(queue.clone());

    assert_eq!(run_due(&worker).await, 7);

    let mut finished = queue.finished.lock().unwrap().clone();
    finished.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        finished,
        vec![
            ("deployment/depl_error".into(), Outcome::Ran),
            ("deployment/depl_late".into(), Outcome::Skipped),
            ("deployment/depl_ok".into(), Outcome::Ran),
            ("deployment/depl_unreadable".into(), Outcome::Dropped),
            ("dream/drm_nohandler".into(), Outcome::Dropped),
        ]
    );
    let retried = queue.retried.lock().unwrap().clone();
    let mut targets: Vec<&str> = retried.iter().map(|(t, _)| t.as_str()).collect();
    targets.sort_unstable();
    assert_eq!(targets, ["deployment/depl_down", "deployment/depl_slow"], "an infra failure and a timeout");
    let now = Utc::now();
    assert!(
        retried.iter().all(|(_, again)| *again >= now - chrono::Duration::seconds(1)
            && *again <= now + chrono::Duration::seconds(2)),
        "the first backoff is up to 2 s: {retried:?}"
    );
    let reported = reported.lock().unwrap().clone();
    assert_eq!(reported.iter().filter(|(e, _)| *e == Ending::Retried).count(), 2);
    for ending in [Ending::Done(Outcome::Ran), Ending::SessionFailed] {
        let lags: Vec<_> = reported.iter().filter(|(e, _)| *e == ending).map(|(_, lag)| *lag).collect();
        assert!(matches!(lags[..], [Some(_)]), "one fire, with its lag, ended {ending:?}: {lags:?}");
    }
    assert!(
        reported
            .iter()
            .filter(|(e, _)| matches!(e, Ending::Done(Outcome::Skipped | Outcome::Dropped)))
            .all(|(_, lag)| lag.is_none()),
        "a skipped or dropped fire never started"
    );
}

#[tokio::test]
async fn a_run_s_lag_is_its_start_minus_its_due_time() {
    let at = Utc::now() - chrono::Duration::minutes(20);
    // With no following occurrence it is never skipped, and it is due 5 s after its listed time.
    let fire = claimed("deployment", "depl_ok", "0 0 31 2 *", at);
    let due = jitter::due_at(fire.spec.as_ref().unwrap(), at);
    let queue = Arc::new(Queue::default());
    *queue.due.lock().unwrap() = vec![fire];
    let (worker, reported) = worker(queue);

    let before = (Utc::now() - due).to_std().unwrap();
    run_due(&worker).await;
    let after = (Utc::now() - due).to_std().unwrap();

    let lag = reported.lock().unwrap()[0].1.unwrap();
    assert!((before..=after).contains(&lag), "{lag:?} is not from {before:?} to {after:?}");
}

#[tokio::test]
async fn a_worker_whose_lease_was_taken_over_reports_nothing() {
    let queue = Arc::new(Queue { lost: true, ..Queue::default() });
    *queue.due.lock().unwrap() = vec![claimed("deployment", "depl_ok", "0 * * * *", hourly_now())];
    let (worker, reported) = worker(queue.clone());
    run_due(&worker).await;
    assert_eq!(queue.finished.lock().unwrap().len(), 1, "it tried");
    assert!(reported.lock().unwrap().is_empty());
}

#[test]
fn the_backoff_doubles_from_2_s_to_5_minutes() {
    for (attempt, longest) in [(1, 2_000), (2, 4_000), (3, 8_000), (9, 300_000), (500, 300_000)] {
        let waits: Vec<i64> = (0..200).map(|_| backoff(attempt).num_milliseconds()).collect();
        assert!(waits.iter().all(|w| (0..=longest).contains(w)), "attempt {attempt}: {waits:?}");
        assert!(waits.iter().any(|w| *w > longest / 2), "attempt {attempt}: jittered over its range");
    }
}

#[tokio::test(start_paused = true)]
async fn a_free_slot_is_refilled_while_a_slow_fire_still_runs() {
    let at = hourly_now();
    let queue = Arc::new(Queue::default());
    let mut due = vec![claimed("deployment", "depl_slow", "0 * * * *", at)];
    due.extend((0..CONCURRENT + 4).map(|i| claimed("deployment", &format!("depl_{i}"), "0 * * * *", at)));
    *queue.due.lock().unwrap() = due;
    let (worker, _) = worker(queue.clone());
    let serving = worker.spawn(Duration::from_secs(1));
    tokio::time::sleep(Duration::from_secs(5)).await;
    serving.abort();
    assert_eq!(queue.finished.lock().unwrap().len(), CONCURRENT + 4, "the fires behind the slow one ran");
    assert!(queue.retried.lock().unwrap().is_empty(), "the slow fire still runs");
    assert!(!queue.limits.lock().unwrap().contains(&0), "a full worker claims nothing");
}

#[tokio::test(start_paused = true)]
async fn a_settlement_write_that_stalls_is_left_for_the_lease() {
    let queue = Arc::new(Queue { stalled: true, ..Queue::default() });
    *queue.due.lock().unwrap() = vec![claimed("deployment", "depl_ok", "0 * * * *", hourly_now())];
    let (worker, reported) = worker(queue.clone());
    let ran = tokio::time::timeout(SETTLE_LIMIT * 2, run_due(&worker)).await;
    assert_eq!(ran.expect("the write is bounded"), 1);
    assert!(reported.lock().unwrap().is_empty(), "nothing is reported for an unwritten ending");
}

/// Writes a subscriber's lines to memory.
#[derive(Clone, Default)]
struct Lines(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Lines {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test(start_paused = true)]
async fn a_fire_cut_at_its_limit_ends_its_operation_as_failed() {
    let (worker, _) = worker(Arc::new(Queue::default()));
    // With one subscriber alive, tracing asks only the thread that first reaches a span, and turns the span off
    // for every thread when that one has none. A second keeps it on for this test.
    let _second = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default());
    let lines = Lines::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::DEBUG)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let slow = claimed("deployment", "depl_slow", "0 * * * *", hourly_now());
    worker.run(slow.spec.as_ref().unwrap(), slow.key.scheduled_at).await.unwrap_err();
    let logged = String::from_utf8(lines.0.lock().unwrap().clone()).unwrap();
    assert!(logged.contains("scheduler.fires::run") && logged.contains("past its limit"), "{logged}");
}
