//! The step queue over live Postgres: claims under a lease, takeovers,
//! wakes during a step, the per-workspace limit, and a session deleted
//! during its step. Gated by `AGENTD_PG_TESTS=1` + `DATABASE_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod org;

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::json;
use sessions::events::{AgentEvent, Event, EventPayload, UserEvent};
use sessions::steps::{Claim, StepEnd, StepWrite, Steps};
use sessions::store::{EngineReads, SessionEventLog, SessionEventReads, SessionsStore, ThreadRead, Wake};
use sessions::types::{Session, SessionId, SessionStatus};
use shared::{OrgId, Timestamp, WorkspaceId};
use store_postgres::{PgBackend, PgSessionEventLog, PgSessionsStore, PgSteps, PgWorkStore};
use work::store::Reach;
use work::types::{Work, WorkData, WorkDataTag, WorkTag};
use work::{WorkItem, WorkReads, WorkState, WorkStore};

fn enabled() -> bool {
    std::env::var("AGENTD_PG_TESTS").as_deref() == Ok("1")
}

async fn backend() -> PgBackend {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://agentd:agentd@localhost:5432/agentd".into());
    let pg = PgBackend::connect(&url).await.unwrap();
    org::ensure(&pg, "org_w").await;
    pg
}

fn uniq_ws(tag: &str) -> WorkspaceId {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    WorkspaceId::new(format!("wrkspc_{tag}{}{n}", Timestamp::now().as_datetime().timestamp_micros()))
}

/// The queue is shared, so these tests take turns.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Rig {
    _turn: tokio::sync::MutexGuard<'static, ()>,
    pg: PgBackend,
    sessions: PgSessionsStore,
    log: PgSessionEventLog,
    steps: Arc<PgSteps>,
}

async fn rig() -> Rig {
    let _turn = SERIAL.lock().await;
    let pg = backend().await;
    Rig {
        _turn,
        sessions: PgSessionsStore::new(pg.clone()),
        log: PgSessionEventLog::new(pg.clone()),
        steps: Arc::new(PgSteps::new(pg.clone())),
        pg,
    }
}

impl Rig {
    async fn session(&self, ws: &WorkspaceId) -> Session {
        let mut s: Session =
            serde_json::from_str(include_str!("../../../../conformance/fixtures/session.create.json"))
                .unwrap();
        s.id = SessionId::generate();
        self.sessions.insert(ws, s.clone(), &[]).await.unwrap();
        s
    }

    /// A client event that wakes the session's step.
    async fn wake(&self, ws: &WorkspaceId, id: &SessionId) -> Event {
        let e = Event::new(EventPayload::User(UserEvent::Interrupt {}));
        self.log.append_events(ws, id, std::slice::from_ref(&e), Wake::Step).await.unwrap();
        e
    }

    /// Claims until it takes `id`'s step; any other step goes back at once,
    /// and an empty or busy queue is tried a few more times.
    async fn claim_of(&self, owner: &str, lease: i64, id: &SessionId) -> Option<Claim> {
        let mut empty = 0;
        for _ in 0..500 {
            let Some(c) = self.steps.claim(owner, lease, 1000).await.unwrap() else {
                empty += 1;
                if empty > 5 {
                    return None;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                continue;
            };
            if c.session == *id {
                return Some(c);
            }
            self.steps.defer(&c, 0).await.unwrap();
        }
        None
    }
}

fn reply() -> Event {
    let mut e = Event::new(AgentEvent::Message { content: vec![] }.into());
    e.processed_at = Some(Timestamp::now());
    e
}

fn running(s: &mut Session) -> bool {
    s.status = SessionStatus::Running;
    true
}

#[tokio::test]
async fn a_client_event_queues_its_session_once_and_two_claimers_never_take_one_step() {
    // S-1, S-2.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("claim");
    let s = r.session(&ws).await;
    r.wake(&ws, &s.id).await;
    r.wake(&ws, &s.id).await;
    let claims: Vec<_> = (0..4)
        .map(|i| {
            let steps = r.steps.clone();
            tokio::spawn(async move { steps.claim(&format!("w{i}"), 60, 1000).await.unwrap() })
        })
        .collect();
    let mut ours = Vec::new();
    for c in claims {
        let Some(c) = c.await.unwrap() else { continue };
        // Another test's step goes back at once.
        if c.session != s.id {
            r.steps.defer(&c, 0).await.unwrap();
            continue;
        }
        ours.push(c);
    }
    assert!(ours.len() <= 1, "one step, one holder: {ours:?}");
    let held = match ours.pop() {
        Some(c) => c,
        None => r.claim_of("w9", 60, &s.id).await.unwrap(),
    };
    assert_eq!((held.attempts, held.wakes), (1, 1), "two wakes, one row");
    assert!(r.claim_of("w-check", 60, &s.id).await.is_none(), "a held step is not claimed again");
}

#[tokio::test]
async fn a_step_writes_and_commits_while_it_holds_its_claim() {
    // S-3: the read client events are stamped, the events appended and the
    // session row changed in the step's writes.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("commit");
    let s = r.session(&ws).await;
    let asked = r.wake(&ws, &s.id).await;
    let c = r.claim_of("w1", 60, &s.id).await.unwrap();
    let start = reply();
    let wrote = r
        .steps
        .write(
            &c,
            60,
            StepWrite {
                read: std::slice::from_ref(&asked.id),
                at: Timestamp::now(),
                events: std::slice::from_ref(&start),
                engine: &[],
                session: Some(&running),
                deliveries: None,
                wake: &[],
            },
        )
        .await
        .unwrap();
    assert!(wrote);
    assert_eq!(r.sessions.get(&ws, &s.id).await.unwrap().status, SessionStatus::Running);
    let last = reply();
    let done = r
        .steps
        .commit(
            &c,
            StepEnd::Done,
            StepWrite {
                read: &[],
                at: Timestamp::now(),
                events: std::slice::from_ref(&last),
                engine: &[],
                session: None,
                deliveries: None,
                wake: &[],
            },
        )
        .await
        .unwrap()
        .is_some();
    assert!(done);
    let events = r.log.events(&ws, &s.id).await.unwrap();
    assert_eq!(events.len(), 3);
    assert!(events[0].processed_at.is_some(), "the read event is stamped");
    assert_eq!((events[1].id.clone(), events[2].id.clone()), (start.id, last.id));
    assert!(r.claim_of("w2", 60, &s.id).await.is_none(), "a finished step leaves the queue");
}

#[tokio::test]
async fn a_lease_that_runs_out_is_taken_over_and_the_late_commit_rolls_back() {
    // S-4, S-5.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("takeover");
    let s = r.session(&ws).await;
    r.wake(&ws, &s.id).await;
    let first = r.claim_of("slow", 1, &s.id).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1300)).await;
    let second = r.claim_of("fast", 60, &s.id).await.unwrap();
    assert_eq!(second.attempts, first.attempts + 1);
    let late = reply();
    let none: &[Event] = std::slice::from_ref(&late);
    assert!(
        !r.steps
            .write(
                &first,
                60,
                StepWrite {
                    read: &[],
                    at: Timestamp::now(),
                    events: none,
                    engine: &[],
                    session: None,
                    deliveries: None,
                    wake: &[],
                }
            )
            .await
            .unwrap()
    );
    assert!(
        !r.steps
            .commit(
                &first,
                StepEnd::Done,
                StepWrite {
                    read: &[],
                    at: Timestamp::now(),
                    events: none,
                    engine: &[],
                    session: None,
                    deliveries: None,
                    wake: &[],
                }
            )
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        r.steps
            .commit(
                &second,
                StepEnd::Done,
                StepWrite {
                    read: &[],
                    at: Timestamp::now(),
                    events: &[reply()],
                    engine: &[],
                    session: None,
                    deliveries: None,
                    wake: &[],
                }
            )
            .await
            .unwrap()
            .is_some()
    );
    let events = r.log.events(&ws, &s.id).await.unwrap();
    assert_eq!(events.len(), 2, "the late commit appended nothing");
    assert!(events.iter().all(|e| e.id != late.id));
}

#[tokio::test]
async fn a_wake_during_a_step_runs_another_step_after_its_commit() {
    // S-6.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("wake");
    let s = r.session(&ws).await;
    r.wake(&ws, &s.id).await;
    let c = r.claim_of("w1", 60, &s.id).await.unwrap();
    r.wake(&ws, &s.id).await;
    assert!(
        r.steps
            .commit(
                &c,
                StepEnd::Done,
                StepWrite {
                    read: &[],
                    at: Timestamp::now(),
                    events: &[reply()],
                    engine: &[],
                    session: None,
                    deliveries: None,
                    wake: &[],
                }
            )
            .await
            .unwrap()
            .is_some()
    );
    let next = r.claim_of("w2", 60, &s.id).await.unwrap();
    assert_eq!(next.attempts, c.attempts + 1);
    assert!(
        r.steps
            .commit(
                &next,
                StepEnd::Again,
                StepWrite {
                    read: &[],
                    at: Timestamp::now(),
                    events: &[],
                    engine: &[],
                    session: None,
                    deliveries: None,
                    wake: &[],
                }
            )
            .await
            .unwrap()
            .is_some()
    );
    assert!(r.claim_of("w3", 60, &s.id).await.is_some(), "a step that goes on is due again");
}

#[tokio::test]
async fn a_session_deleted_during_its_step_rolls_the_commit_back_and_runs_no_more_steps() {
    // E-4 with S1.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("delstep");
    let s = r.session(&ws).await;
    r.wake(&ws, &s.id).await;
    let c = r.claim_of("w1", 60, &s.id).await.unwrap();
    r.sessions.delete(&ws, &s.id).await.unwrap();
    let late = reply();
    assert!(
        !r.steps
            .commit(
                &c,
                StepEnd::Done,
                StepWrite {
                    read: &[],
                    at: Timestamp::now(),
                    events: std::slice::from_ref(&late),
                    engine: &[],
                    session: None,
                    deliveries: None,
                    wake: &[],
                }
            )
            .await
            .unwrap()
            .is_some()
    );
    assert!(r.claim_of("w2", 60, &s.id).await.is_none());
    assert_eq!(r.event_rows(&late).await, 0, "nothing appended for a deleted session");
}

#[derive(diesel::QueryableByName)]
struct Count {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    n: i64,
}

impl Rig {
    /// The `session_events` rows of `event`, in any session.
    async fn event_rows(&self, event: &Event) -> i64 {
        use diesel_async::RunQueryDsl;
        let mut conn = self.pg.diesel.get().await.unwrap();
        let row: Count = diesel::sql_query("SELECT count(*) AS n FROM session_events WHERE event_id = $1")
            .bind::<diesel::sql_types::Text, _>(event.id.as_str())
            .get_result(&mut *conn)
            .await
            .unwrap();
        row.n
    }
}

#[tokio::test]
async fn a_workspace_at_its_limit_waits_and_the_others_run() {
    // M-1: the claim's per-workspace count.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let (busy, other) = (uniq_ws("busy"), uniq_ws("other"));
    let (a, b, o) = (r.session(&busy).await, r.session(&busy).await, r.session(&other).await);
    for (ws, s) in [(&busy, &a), (&busy, &b), (&other, &o)] {
        r.wake(ws, &s.id).await;
    }
    let held = r.claim_of("w1", 60, &a.id).await.unwrap();
    let mut seen_b = false;
    let mut seen_o = false;
    // A claim that meets the busy workspace defers it and takes nothing.
    for _ in 0..200 {
        let Some(c) = r.steps.claim("w2", 60, 1).await.unwrap() else { continue };
        seen_b |= c.session == b.id;
        seen_o |= c.session == o.id;
        r.steps.defer(&c, 0).await.unwrap();
        if seen_o {
            break;
        }
    }
    assert!(!seen_b, "the busy workspace's next step waits");
    assert!(seen_o, "another workspace runs");
    r.steps
        .commit(
            &held,
            StepEnd::Done,
            StepWrite {
                read: &[],
                at: Timestamp::now(),
                events: &[],
                engine: &[],
                session: None,
                deliveries: None,
                wake: &[],
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_step_that_parks_a_built_in_call_queues_the_stopped_work_item_again() {
    // L-8.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let work = PgWorkStore::new(r.pg.clone());
    let ws = uniq_ws("requeue");
    let s = r.session(&ws).await;
    let now = Timestamp::now();
    let item = WorkItem {
        workspace: ws.clone(),
        org: OrgId::new("org_w"),
        queue: "env_steps".into(),
        work: Work {
            id: s.id.to_string(),
            acknowledged_at: None,
            actor: None,
            created_at: now,
            data: WorkData { id: s.id.to_string(), tag: WorkDataTag::Session },
            environment_id: "env_steps".into(),
            latest_heartbeat_at: None,
            metadata: BTreeMap::new(),
            secret: None,
            started_at: Some(now),
            state: WorkState::Queued,
            stop_requested_at: None,
            stopped_at: None,
            tag: WorkTag::Work,
        },
        last_heartbeat: None,
        lease_until: None,
        handed_out_at: None,
    };
    work.queue(&item).await.unwrap();
    work.stop(&ws, s.id.as_str(), &Reach::default(), true, now).await.unwrap();
    r.wake(&ws, &s.id).await;
    let c = r.claim_of("w1", 60, &s.id).await.unwrap();
    r.steps
        .commit(
            &c,
            StepEnd::Requeue,
            StepWrite {
                read: &[],
                at: Timestamp::now(),
                events: &[reply()],
                engine: &[],
                session: None,
                deliveries: None,
                wake: &[],
            },
        )
        .await
        .unwrap();
    let got = work.get(&ws, s.id.as_str(), &Reach::default()).await.unwrap().unwrap();
    assert_eq!(
        (got.work.state, got.queue.as_str()),
        (WorkState::Queued, "env_steps"),
        "{:?}",
        json!(got.work.state)
    );
}

#[tokio::test]
async fn the_counts_see_due_and_leased_steps() {
    // R-2.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("counts");
    let (a, b) = (r.session(&ws).await, r.session(&ws).await);
    r.wake(&ws, &a.id).await;
    r.wake(&ws, &b.id).await;
    let before = r.steps.counts().await.unwrap();
    let c = r.claim_of("w1", 60, &a.id).await.unwrap();
    let after = r.steps.counts().await.unwrap();
    assert!(after.leased >= 1 && before.due >= 2, "{before:?} {after:?}");
    r.steps
        .commit(
            &c,
            StepEnd::Done,
            StepWrite {
                read: &[],
                at: Timestamp::now(),
                events: &[],
                engine: &[],
                session: None,
                deliveries: None,
                wake: &[],
            },
        )
        .await
        .unwrap();
}

#[derive(diesel::QueryableByName)]
struct DueIn {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    seconds: i64,
}

#[tokio::test]
async fn a_workspace_at_its_limit_defers_its_lapsed_step_and_keeps_a_later_one() {
    // M-1: a lapsed lease in a busy workspace holds up no other workspace,
    // and the deferral leaves a step due later as it was.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let (busy, other) = (uniq_ws("lapsed"), uniq_ws("free"));
    let (a, b, c, o) =
        (r.session(&busy).await, r.session(&busy).await, r.session(&busy).await, r.session(&other).await);
    for s in [&a, &b, &c] {
        r.wake(&busy, &s.id).await;
    }
    let held = r.claim_of("w1", 60, &a.id).await.unwrap();
    r.claim_of("w1", 1, &b.id).await.unwrap();
    let later = r.claim_of("w1", 60, &c.id).await.unwrap();
    r.steps.defer(&later, 60).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
    r.wake(&other, &o.id).await;
    let mut seen_o = false;
    for _ in 0..200 {
        let Some(claim) = r.steps.claim("w2", 60, 1).await.unwrap() else { continue };
        assert_ne!(claim.session, b.id, "the busy workspace's lapsed step waits");
        seen_o |= claim.session == o.id;
        r.steps.defer(&claim, 0).await.unwrap();
        if seen_o {
            break;
        }
    }
    assert!(seen_o, "another workspace runs");
    let mut conn = r.pg.diesel.get().await.unwrap();
    let q = diesel::sql_query(
        "SELECT extract(epoch FROM due_at - now())::bigint AS seconds FROM loop_steps WHERE session_id = $1 AND thread_id = ''",
    )
    .bind::<diesel::sql_types::Text, _>(c.id.as_str());
    let due: DueIn = diesel_async::RunQueryDsl::get_result(q, &mut *conn).await.unwrap();
    assert!(due.seconds > 50, "a step deferred for a minute stays deferred: {}s", due.seconds);
    let w = StepWrite {
        read: &[],
        at: Timestamp::now(),
        events: &[],
        engine: &[],
        session: None,
        deliveries: None,
        wake: &[],
    };
    r.steps.commit(&held, StepEnd::Done, w).await.unwrap();
}

#[tokio::test]
async fn what_a_step_keeps_beside_an_event_only_the_engine_read_returns() {
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("kept");
    let s = r.session(&ws).await;
    r.wake(&ws, &s.id).await;
    let c = r.claim_of("w1", 60, &s.id).await.unwrap();
    let said = reply();
    let kept = [(said.id.clone(), json!({"thinking": [{"type": "redacted_thinking", "data": "enc"}]}))];
    let write = StepWrite {
        read: &[],
        at: Timestamp::now(),
        events: std::slice::from_ref(&said),
        engine: &kept,
        session: None,
        deliveries: None,
        wake: &[],
    };
    r.steps.commit(&c, StepEnd::Done, write).await.unwrap();
    let read = r.log.step_events(&ws, &s.id).await.unwrap();
    let (event, engine) = read.iter().find(|(e, _)| e.id == said.id).unwrap();
    let mut engine = engine.clone().unwrap();
    assert!(
        engine.as_object_mut().unwrap().remove("seq").is_some_and(|seq| seq.is_i64()),
        "the read names its seq"
    );
    assert_eq!(engine, kept[0].1);
    assert!(serde_json::to_value(event).unwrap().get("engine").is_none(), "the event as the API serves it");
}

#[tokio::test]
async fn a_second_checkpoint_of_one_covered_event_rolls_back_as_a_lost_claim() {
    // CP-9: V11's unique index on a thread's checkpoint and its covered seq.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("ckpt");
    let s = r.session(&ws).await;
    let checkpoint = || {
        let mut e = Event::new(AgentEvent::ThreadContextCompacted {}.into());
        e.processed_at = Some(Timestamp::now());
        let kept =
            json!({"checkpoint": {"through": e.id.as_str(), "through_seq": 7, "model": "m", "summary": "s"}});
        (e.clone(), [(e.id, kept)])
    };
    let mut ends = Vec::new();
    for _ in 0..2 {
        let asked = r.wake(&ws, &s.id).await;
        let c = r.claim_of("w1", 60, &s.id).await.unwrap();
        let (event, engine) = checkpoint();
        let write = StepWrite {
            read: std::slice::from_ref(&asked.id),
            at: Timestamp::now(),
            events: std::slice::from_ref(&event),
            engine: &engine,
            session: None,
            deliveries: None,
            wake: &[],
        };
        ends.push(r.steps.commit(&c, StepEnd::Done, write).await.unwrap().is_some());
    }
    assert_eq!(ends, [true, false], "the duplicate commits nothing");
    let kept = r.log.step_events(&ws, &s.id).await.unwrap();
    let count = kept
        .iter()
        .filter(|(e, _)| matches!(e.payload, EventPayload::Agent(AgentEvent::ThreadContextCompacted {})))
        .count();
    assert_eq!(count, 1);
}

#[tokio::test]
async fn a_step_left_behind_by_a_deleted_session_ends_on_its_next_claim() {
    // A thread's commit raced the delete and left the session's own step:
    // its next claim, with nothing to write, removes it.
    if !enabled() {
        return;
    }
    let r = rig().await;
    let ws = uniq_ws("orphan");
    let s = r.session(&ws).await;
    r.sessions.delete(&ws, &s.id).await.unwrap();
    let mut conn = r.pg.diesel.get().await.unwrap();
    let q = diesel::sql_query("INSERT INTO loop_steps (workspace_id, session_id) VALUES ($1, $2)")
        .bind::<diesel::sql_types::Text, _>(ws.as_str())
        .bind::<diesel::sql_types::Text, _>(s.id.as_str());
    diesel_async::RunQueryDsl::execute(q, &mut *conn).await.unwrap();
    let c = r.claim_of("w1", 60, &s.id).await.expect("the step left behind is due");
    let nothing = StepWrite {
        read: &[],
        at: Timestamp::now(),
        events: &[],
        engine: &[],
        session: None,
        deliveries: None,
        wake: &[],
    };
    assert!(
        r.steps.commit(&c, StepEnd::Done, nothing).await.unwrap().is_some(),
        "a step with nothing to write ends"
    );
    assert!(r.claim_of("w2", 60, &s.id).await.is_none(), "the step is gone");
}

#[tokio::test]
async fn a_thread_s_commit_and_its_session_s_delete_at_once_never_deadlock_and_leave_no_step() {
    // The commit wakes the session's own step while the delete removes the
    // session: both finish, and any step the race leaves ends on its next
    // claim, so no step outlives the session.
    if !enabled() {
        return;
    }
    let r = rig().await;
    for round in 0..20 {
        let ws = uniq_ws(&format!("race{round}"));
        let s = r.session(&ws).await;
        let thread = sessions::types::ThreadId::generate();
        let mut conn = r.pg.diesel.get().await.unwrap();
        let q = diesel::sql_query(
            "INSERT INTO loop_steps (workspace_id, session_id, thread_id) VALUES ($1, $2, $3)",
        )
        .bind::<diesel::sql_types::Text, _>(ws.as_str())
        .bind::<diesel::sql_types::Text, _>(s.id.as_str())
        .bind::<diesel::sql_types::Text, _>(thread.as_str());
        diesel_async::RunQueryDsl::execute(q, &mut *conn).await.unwrap();
        drop(conn);
        let c = r.claim_of("w1", 60, &s.id).await.expect("the thread's step is due");
        assert_eq!(c.thread.as_ref(), Some(&thread));
        let nothing = StepWrite {
            read: &[],
            at: Timestamp::now(),
            events: &[],
            engine: &[],
            session: None,
            deliveries: None,
            wake: &[],
        };
        let (committed, deleted) =
            tokio::join!(r.steps.commit(&c, StepEnd::Done, nothing), r.sessions.delete(&ws, &s.id));
        committed.expect("the commit ends without a deadlock");
        deleted.expect("the delete ends without a deadlock");
        while let Some(left) = r.claim_of("w2", 60, &s.id).await {
            let w = StepWrite {
                read: &[],
                at: Timestamp::now(),
                events: &[],
                engine: &[],
                session: None,
                deliveries: None,
                wake: &[],
            };
            assert!(
                r.steps.commit(&left, StepEnd::Done, w).await.unwrap().is_some(),
                "a step left behind ends"
            );
        }
    }
}

#[tokio::test]
async fn a_session_step_s_commit_and_a_thread_s_commit_at_once_never_deadlock() {
    // The session's step wakes the thread while the thread's step wakes the
    // session's, and both change the session's row: rows lock in one order,
    // the session's own step, the thread's, then the session, so both end.
    if !enabled() {
        return;
    }
    let r = rig().await;
    for round in 0..20 {
        let ws = uniq_ws(&format!("order{round}"));
        let s = r.session(&ws).await;
        r.wake(&ws, &s.id).await;
        let thread = sessions::types::ThreadId::generate();
        let mut conn = r.pg.diesel.get().await.unwrap();
        let q = diesel::sql_query(
            "INSERT INTO loop_steps (workspace_id, session_id, thread_id) VALUES ($1, $2, $3)",
        )
        .bind::<diesel::sql_types::Text, _>(ws.as_str())
        .bind::<diesel::sql_types::Text, _>(s.id.as_str())
        .bind::<diesel::sql_types::Text, _>(thread.as_str());
        diesel_async::RunQueryDsl::execute(q, &mut *conn).await.unwrap();
        drop(conn);
        let a = r.claim_of("w1", 60, &s.id).await.expect("a step is due");
        let b = r.claim_of("w2", 60, &s.id).await.expect("the other step is due");
        let (own, mine) = match a.thread.is_none() {
            true => (a, b),
            false => (b, a),
        };
        assert_eq!(mine.thread.as_ref(), Some(&thread));
        let woken = [thread.clone()];
        let settle = StepWrite {
            read: &[],
            at: Timestamp::now(),
            events: &[],
            engine: &[],
            session: Some(&running),
            deliveries: None,
            wake: &woken,
        };
        let end = StepWrite { wake: &[], ..settle };
        let (settled, ended) = tokio::join!(
            r.steps.commit(&own, StepEnd::Done, settle),
            r.steps.commit(&mine, StepEnd::Done, end)
        );
        assert!(settled.expect("the session's step ends without a deadlock").is_some(), "and commits");
        assert!(ended.expect("the thread's step ends without a deadlock").is_some(), "and commits");
    }
}

/// A thread's read from its latest checkpoint.
const FROM_CHECKPOINT: ThreadRead = ThreadRead { whole: false };

#[tokio::test]
async fn a_thread_s_read_keeps_its_own_events_and_what_it_needs_of_the_rest() {
    // S-3: a thread's step reads its own events from its latest checkpoint,
    // the session's events, the outcome spans and the client events that
    // answer no call; the cost sum still counts every thread's calls.
    if !enabled() {
        return;
    }
    use sessions::events::{EventId, ModelUsage, SessionEvent, SpanEvent, SpanModelUsage};
    use sessions::types::ThreadId;
    let r = rig().await;
    let ws = uniq_ws("scope");
    let s = r.session(&ws).await;
    let (mine, other) = (ThreadId::generate(), ThreadId::generate());
    let on = |payload: EventPayload, thread: Option<&ThreadId>| {
        let mut e = Event::new(payload);
        e.processed_at = Some(Timestamp::now());
        e.session_thread_id = thread.cloned();
        e
    };
    let call = |thread| {
        let tool = AgentEvent::ToolUse {
            name: "bash".into(),
            input: json!({}),
            evaluated_permission: None,
            evaluation: None,
        };
        on(tool.into(), Some(thread))
    };
    // An answer with no thread, as a custom tool's result comes: it is read
    // by the call it answers.
    let answer = |to: &Event| {
        let result = UserEvent::ToolResult { tool_use_id: to.id.clone(), content: vec![], is_error: false };
        on(result.into(), None)
    };
    let end = |thread| {
        let tokens = ModelUsage {
            input_tokens: 10,
            cache_creation_input_tokens: 1,
            output_tokens: 3,
            ..ModelUsage::default()
        };
        let usage = SpanModelUsage { tokens, speed: None };
        let span = SpanEvent::ModelRequestEnd {
            model_request_start_id: EventId::generate(),
            is_error: false,
            model_usage: usage,
        };
        on(span.into(), Some(thread))
    };
    let (my_call, other_call) = (call(&mine), call(&other));
    let events = vec![
        on(SessionEvent::ThreadCreated { agent_name: "a".into() }.into(), Some(&mine)),
        on(AgentEvent::Message { content: vec![] }.into(), None),
        on(AgentEvent::Message { content: vec![] }.into(), Some(&mine)),
        my_call.clone(),
        other_call.clone(),
        answer(&my_call),
        answer(&other_call),
        on(UserEvent::Message { content: vec![] }.into(), None),
        on(SpanEvent::ModelRequestStart {}.into(), Some(&other)),
        end(&mine),
        end(&other),
    ];
    let cost = |e: &Event, n: u64| (e.id.clone(), json!({"list_cost_nanos": n}));
    let commit = async |events: &[Event], engine: &[(EventId, serde_json::Value)]| {
        r.wake(&ws, &s.id).await;
        let c = r.claim_of("w1", 60, &s.id).await.unwrap();
        let write = StepWrite {
            read: &[],
            at: Timestamp::now(),
            events,
            engine,
            session: None,
            deliveries: None,
            wake: &[],
        };
        assert!(r.steps.commit(&c, StepEnd::Done, write).await.unwrap().is_some());
    };
    commit(&events, &[cost(&events[9], 5), cost(&events[10], 7)]).await;
    let ids = |read: Vec<(Event, Option<serde_json::Value>)>, of: &[Event]| -> Vec<usize> {
        read.iter().filter_map(|(e, _)| of.iter().position(|x| x.id == e.id)).collect()
    };
    let read = ids(r.log.thread_events(&ws, &s.id, Some(&mine), FROM_CHECKPOINT).await.unwrap(), &events);
    assert_eq!(read, [0, 2, 3, 5, 7, 9], "its creation, its events, its answer, the client's message");
    let primary = ids(r.log.thread_events(&ws, &s.id, None, FROM_CHECKPOINT).await.unwrap(), &events);
    assert_eq!(primary, [0, 1, 5, 6, 7], "the primary's events, the answers with no thread among them");
    let calls = r.log.calls(&ws, &s.id, "list_cost_nanos").await.unwrap();
    let want = sessions::store::Calls {
        cache_read_input_tokens: 0,
        input_tokens: 22,
        output_tokens: 6,
        unpriced: 0,
        cost: 12,
    };
    assert_eq!(calls, want);
    // A checkpoint covering through my call: the thread resumes from it.
    let all = r.log.step_events(&ws, &s.id).await.unwrap();
    let seq =
        all.iter().find(|(e, _)| e.id == my_call.id).and_then(|(_, k)| k.as_ref()?.get("seq")?.as_i64());
    let compacted = on(AgentEvent::ThreadContextCompacted {}.into(), Some(&mine));
    let kept = json!({"checkpoint": {"through": my_call.id.as_str(), "through_seq": seq.unwrap(), "model": "m", "summary": "s"}});
    commit(std::slice::from_ref(&compacted), &[(compacted.id.clone(), kept)]).await;
    let mut later = events.clone();
    later.push(compacted);
    let read = ids(r.log.thread_events(&ws, &s.id, Some(&mine), FROM_CHECKPOINT).await.unwrap(), &later);
    assert_eq!(read, [0, 3, 5, 7, 9, 11], "from the covered call on, with the checkpoint");
    let session = ids(r.log.step_events(&ws, &s.id).await.unwrap(), &later);
    assert_eq!(session, [0, 1, 3, 4, 5, 6, 7, 8, 9, 10, 11], "each thread from its own checkpoint");
    // A later checkpoint whose prompt sends an input numbered below its covered
    // event: the read starts at that input, and the covered seq stays its own.
    let all = r.log.thread_events(&ws, &s.id, Some(&mine), ThreadRead { whole: true }).await.unwrap();
    let seq_of = |id: &sessions::events::EventId| {
        all.iter().find(|(e, _)| e.id == *id).and_then(|(_, k)| k.as_ref()?.get("seq")?.as_i64()).unwrap()
    };
    let (covered, from) = (seq_of(&later[9].id), seq_of(&later[2].id));
    let again = on(AgentEvent::ThreadContextCompacted {}.into(), Some(&mine));
    let kept = json!({"checkpoint": {"through": later[9].id.as_str(), "through_seq": covered, "from_seq": from,
        "model": "m", "summary": "s"}});
    commit(std::slice::from_ref(&again), &[(again.id.clone(), kept)]).await;
    later.push(again);
    let read = ids(r.log.thread_events(&ws, &s.id, Some(&mine), FROM_CHECKPOINT).await.unwrap(), &later);
    assert_eq!(read, [0, 2, 3, 5, 7, 9, 11, 12], "from the moved input on, the latest checkpoint's");
}

#[tokio::test]
async fn a_thread_reads_its_results_whole_and_the_session_step_without_content() {
    // A thread's prompt carries every result; the session's own step builds
    // no prompt and reads no processed result's content.
    if !enabled() {
        return;
    }
    use sessions::events::EventId;
    use sessions::types::ThreadId;
    let r = rig().await;
    let ws = uniq_ws("whole");
    let s = r.session(&ws).await;
    let mine = ThreadId::generate();
    let on = |payload: EventPayload| {
        let mut e = Event::new(payload);
        e.processed_at = Some(Timestamp::now());
        e.session_thread_id = Some(mine.clone());
        e
    };
    let result = || {
        let content = vec![shared::ContentBlock::text("output")];
        on(UserEvent::ToolResult { tool_use_id: EventId::generate(), content, is_error: false }.into())
    };
    let events = vec![result(), result(), result()];
    r.wake(&ws, &s.id).await;
    let c = r.claim_of("w1", 60, &s.id).await.unwrap();
    let write = StepWrite {
        read: &[],
        at: Timestamp::now(),
        events: &events,
        engine: &[],
        session: None,
        deliveries: None,
        wake: &[],
    };
    assert!(r.steps.commit(&c, StepEnd::Done, write).await.unwrap().is_some());
    let whole = |read: Vec<(Event, Option<serde_json::Value>)>| -> Vec<bool> {
        let of = |e: &Event| match &e.payload {
            EventPayload::User(UserEvent::ToolResult { content, .. }) => Some(!content.is_empty()),
            _ => None,
        };
        read.iter().filter(|(e, _)| events.iter().any(|x| x.id == e.id)).filter_map(|(e, _)| of(e)).collect()
    };
    let read = r.log.thread_events(&ws, &s.id, Some(&mine), FROM_CHECKPOINT).await.unwrap();
    assert_eq!(whole(read), [true, true, true]);
    assert_eq!(whole(r.log.step_events(&ws, &s.id).await.unwrap()), [false, false, false]);
}

#[tokio::test]
async fn a_commit_names_each_thread_whose_turn_it_ends_once_and_never_a_grader_s() {
    if !enabled() {
        return;
    }
    use sessions::events::{SessionEvent, StopReason};
    use sessions::types::{ThreadId, primary_thread_id};
    let r = rig().await;
    let ws = uniq_ws("turns");
    let s = r.session(&ws).await;
    let (primary, delegate, grader) = (primary_thread_id(&s.id), ThreadId::generate(), ThreadId::generate());
    let on = |thread: &ThreadId, payload: SessionEvent| {
        let mut e = Event::new(payload.into());
        e.processed_at = Some(Timestamp::now());
        e.session_thread_id = Some(thread.clone());
        e
    };
    let created = |t| on(t, SessionEvent::ThreadCreated { agent_name: "a".into() });
    let runs = |t| on(t, SessionEvent::ThreadStatusRunning { agent_name: "a".into() });
    let idles = |t| {
        let stop_reason = StopReason::EndTurn {};
        on(t, SessionEvent::ThreadStatusIdle { agent_name: "a".into(), stop_reason, stop_details: None })
    };
    let commit = async |events: Vec<Event>| {
        r.wake(&ws, &s.id).await;
        let c = r.claim_of("w1", 60, &s.id).await.unwrap();
        let write = StepWrite {
            read: &[],
            at: Timestamp::now(),
            events: &events,
            engine: &[],
            session: None,
            deliveries: None,
            wake: &[],
        };
        r.steps.commit(&c, StepEnd::Done, write).await.unwrap().unwrap()
    };
    let none: Vec<ThreadId> = Vec::new();
    assert_eq!(commit(vec![idles(&primary)]).await, none, "it never started");
    let started = vec![runs(&primary), created(&delegate), runs(&delegate), runs(&grader)];
    assert_eq!(commit(started).await, none);
    let ended = commit(vec![idles(&primary), idles(&delegate), idles(&grader)]).await;
    assert_eq!(ended, [primary.clone(), delegate.clone()]);
    assert_eq!(commit(vec![idles(&primary), idles(&delegate)]).await, none, "its turn had ended");
    assert_eq!(commit(vec![runs(&primary)]).await, none);
    assert_eq!(commit(vec![idles(&primary)]).await, [primary], "a turn of its own");
}
