//! A loop worker: steps claimed from the queue while the replica's memory is
//! under its target, each run and committed by itself. The worker holds a database connection only
//! while it claims, reads or writes, and nothing between steps.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use files::FilesService;
use sessions::signals::{Signal, Signals};
use sessions::steps::Steps;
use sessions::store::{SessionEventLog, SessionsStore};
use work::WorkService;

use crate::model::ModelClient;
use crate::model::budget::ModelBudget;
use crate::model::retry::Retry;

mod compact;
mod cutoff;
mod fit;
mod grade;
mod keep;
mod mcp;
mod memory;
mod read;
mod reply;
mod request;
mod rubrics;
mod session;
mod settle;
mod stall;
mod status;
mod step;
mod take;
mod team;
#[cfg(test)]
mod tests;
mod turn;
mod usage;
mod watch;
mod write;

/// How long an idle worker waits for a signal before it looks again.
const IDLE: Duration = Duration::from_secs(1);
/// The stores a step reads and writes.
#[derive(Clone)]
pub struct Stores {
    /// The step queue.
    pub steps: Arc<dyn Steps>,
    /// The session rows.
    pub sessions: Arc<dyn SessionsStore>,
    /// The event log.
    pub log: Arc<dyn SessionEventLog>,
    /// The work items, where the session's worker runs its built-in calls.
    pub work: Arc<WorkService>,
    /// The files outcomes name as rubrics.
    pub files: Arc<FilesService>,
    /// The skills agents name, listed in their prompts.
    pub skills: Arc<skills::SkillsService>,
    /// The agents' MCP servers.
    pub mcp: crate::mcp::Mcp,
}

/// The model a step calls.
#[derive(Clone)]
pub struct Models {
    /// The provider clients.
    pub client: Arc<dyn ModelClient>,
    /// How a call is retried.
    pub retry: Retry,
    /// The account-wide budget.
    pub budget: Arc<dyn ModelBudget>,
    /// The output cap per call (`AGENTD_MAX_OUTPUT_TOKENS`); `None` leaves it
    /// to [`crate::model::Limits::max_tokens`].
    pub max_tokens: Option<u32>,
    /// The calls a turn may make to continue responses cut off at the output
    /// cap (`AGENTD_MAX_CONTINUATIONS`).
    pub continuations: u32,
    /// Ask for a summary of each call's thinking and serve it on
    /// `agent.thinking` (`AGENTD_THINKING_DISPLAY=summarized`).
    pub summarized_thinking: bool,
    /// How prompts are kept inside their model's window.
    pub compaction: crate::turn::compact::Compaction,
}

impl std::fmt::Debug for Stores {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stores").finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Models {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Models")
            .field("retry", &self.retry)
            .field("max_tokens", &self.max_tokens)
            .field("continuations", &self.continuations)
            .finish_non_exhaustive()
    }
}

/// How the worker claims.
#[derive(Debug, Clone)]
pub struct Settings {
    /// This worker's name on the leases it takes.
    pub owner: String,
    /// A claim's lease, renewed every third of it while the step runs.
    pub lease: Duration,
    /// Steps held at once per workspace (`AGENTD_MODEL_CONCURRENCY_PER_WORKSPACE`).
    pub per_workspace: i64,
    /// The share of the replica's memory limit below which this worker
    /// claims steps (`AGENTD_MEMORY_TARGET`).
    pub memory_target: f64,
}

impl Settings {
    fn lease_seconds(&self) -> i64 {
        i64::try_from(self.lease.as_secs()).unwrap_or(i64::MAX)
    }
}

/// The loop.
#[derive(Clone)]
pub struct Loop {
    stores: Stores,
    models: Models,
    signals: Arc<dyn Signals>,
    settings: Settings,
}

impl std::fmt::Debug for Loop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loop").field("settings", &self.settings).finish_non_exhaustive()
    }
}

impl Loop {
    /// A loop over `stores` calling `models`, telling every replica's
    /// streams through `signals`.
    pub fn new(stores: Stores, models: Models, signals: Arc<dyn Signals>, settings: Settings) -> Self {
        Self { stores, models, signals, settings }
    }

    /// Claim and run steps until the task is aborted.
    pub fn spawn(self) -> tokio::task::JoinHandle<()> {
        let me = Arc::new(self);
        crate::metrics::prime();
        shared::task::detach(async move {
            let running = Arc::new(AtomicUsize::new(0));
            let mut woken = me.signals.subscribe();
            loop {
                if !me.admits(running.load(Ordering::Acquire)).await {
                    continue;
                }
                let lease = me.settings.lease_seconds();
                let claimed =
                    me.stores.steps.claim(&me.settings.owner, lease, me.settings.per_workspace).await;
                let claim = match claimed {
                    Ok(Some(claim)) => claim,
                    Ok(None) => {
                        let _ = tokio::time::timeout(IDLE, woken.recv()).await;
                        continue;
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "loop: could not claim a step");
                        tokio::time::sleep(IDLE).await;
                        continue;
                    }
                };
                let (worker, held) = (me.clone(), memory::Running::start(&running));
                shared::task::detach(async move {
                    worker.step(claim).await;
                    drop(held);
                });
            }
        })
    }

    /// Tell every replica's streams the session changed.
    #[tracing::instrument(skip_all, name = "engine.worker::publish")]
    async fn publish(&self, signal: &Signal) {
        if let Err(e) = self.signals.publish(signal).await {
            tracing::warn!(session = %signal.session, error = %e, "loop: could not signal the session's streams");
        }
    }
}
