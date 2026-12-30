//! The compaction call that runs instead of a turn when the thread's prompt
//! does not fit its model's window ([`super::fit`]): it writes the thread's
//! checkpoint and keeps the session due, so the next step takes the turn from
//! the summary.

use agents::types::ModelSpeed;
use sessions::events::{AgentEvent, EventId, SpanEvent, SpanModelUsage, StopReason};
use sessions::steps::{Claim, StepEnd};
use sessions::types::{Session, SessionStatus};
use shared::BackendError;
use shared::prices::lists;
use shared::route::route;

use super::Loop;
use super::fit::Compacting;
use super::stall::abandoned;
use super::team::Thread;
use super::turn::{Turn, batch};
use super::usage::{kept, provider, spent};
use super::watch::interrupts;
use crate::mcp::McpTool;
use crate::model::{CompactionMode, ModelError, ModelRequest};
use crate::turn::compact::summary;

/// The call a step opened: its turn, its thread and its `span.model_request_start`.
pub(super) struct Opened<'a> {
    pub(super) turn: &'a Turn,
    pub(super) thread: &'a Thread,
    pub(super) start: &'a EventId,
}

impl Loop {
    /// Run `c` with the turn's system prompt and tools, so the prompt cache
    /// holds, and commit its call's end and the thread's checkpoint. A call
    /// that fails or leaves no summary is ended as it came; the next step
    /// takes the turn with the whole prompt. A refused one runs again as a
    /// handoff, unless the client interrupted the session meanwhile.
    #[tracing::instrument(skip_all, name = "engine.worker::compact::compact", err(Debug, level = "debug"))]
    pub(super) async fn compact(
        &self,
        claim: &Claim,
        session: Session,
        opened: Opened<'_>,
        c: Compacting,
        mcp: &[McpTool],
    ) -> Result<(), BackendError> {
        let Opened { turn, thread, start } = opened;
        let (_, mut request) = self.request(&claim.workspace, &session, thread, c.messages, mcp).await;
        request.compaction_blocks &= c.ask.mode == CompactionMode::Provider;
        let mut mode = c.ask.mode;
        request.compact = Some(c.ask);
        let model = request.model.clone();
        let (mut events, mut engine) = (Vec::new(), Vec::new());
        let (retry, client) = (&self.models.retry, self.models.client.as_ref());
        let mut answer = retry.call(client, request.clone()).await;
        let refused =
            mode == CompactionMode::Provider && answer.as_ref().is_err_and(ModelError::refuses_request);
        if refused && !self.interrupted(claim).await? {
            mode = CompactionMode::Handoff;
            let handoff = ModelRequest { compact: Some(c.handoff), compaction_blocks: false, ..request };
            answer = retry.call(client, handoff).await;
        }
        let outcome = match answer {
            Ok(reply) => {
                let (usage, cost) = spent(&reply);
                if let Err(e) = self.models.budget.spend(provider(&model), usage.input_tokens).await {
                    tracing::warn!(session = %claim.session, error = %e, "loop: could not count the call's tokens");
                }
                let end = turn.event(SpanEvent::ModelRequestEnd {
                    model_request_start_id: start.clone(),
                    is_error: false,
                    model_usage: SpanModelUsage {
                        tokens: reply.usage.clone(),
                        speed: Some(ModelSpeed::Standard),
                    },
                });
                engine.extend(cost.map(|c| (end.id.clone(), kept(c))));
                events.push(end);
                let cp = summary::checkpoint(&reply, &model, mode, c.through);
                let outcome = cp.as_ref().map_or("no_summary", |_| "compacted");
                if let Some(cp) = cp {
                    let compacted = turn.event(AgentEvent::ThreadContextCompacted {});
                    engine.push((compacted.id.clone(), cp.kept()));
                    events.push(compacted);
                }
                outcome
            }
            Err(e) => {
                tracing::warn!(session = %claim.session, error = %e, "loop: a compaction call failed");
                events.extend(turn.failed(&claim.session, start, None));
                "failed"
            }
        };
        crate::metrics::compaction(outcome, mode.as_str(), c.reason);
        let anthropic_name = route(&model).and_then(|r| r.anthropic_name(&model));
        let supported = lists().models.map(|m| {
            anthropic_name.and_then(|name| m.anthropic(name)).is_some_and(|listed| listed.compaction)
        });
        tracing::info!(
            session = %claim.session, thread = %thread.id, model = %model, anthropic_name,
            supports_anthropic_compaction = supported.map_or("list not read".into(), |s| s.to_string()),
            mode = mode.as_str(), reason = c.reason, outcome, "loop: the thread compacted"
        );
        let mut done = batch(Vec::new(), Vec::new(), events);
        done.engine = engine;
        self.commit(claim, StepEnd::Again, &done, None).await?;
        Ok(())
    }

    /// Whether the client interrupted `claim`'s session. The session's own
    /// step takes an interrupt and idles the session in one write, so the log
    /// is read first: an interrupt it no longer queues shows in the status.
    #[tracing::instrument(
        skip_all,
        name = "engine.worker::compact::interrupted",
        err(Debug, level = "debug")
    )]
    async fn interrupted(&self, claim: &Claim) -> Result<bool, BackendError> {
        let (ws, id) = (&claim.workspace, &claim.session);
        let queued = interrupts(self.stores.log.as_ref(), ws, id).await.map_err(BackendError::new)?;
        let session = self.stores.sessions.get(ws, id).await.map_err(BackendError::new)?;
        Ok(!queued.is_empty() || session.status != SessionStatus::Running)
    }

    /// A call that cannot start, because its model has no window or the
    /// thread no longer fits it, ends the turn as a failed model call; a grader's round fails with it.
    #[tracing::instrument(skip_all, name = "engine.worker::compact::unfit", err(Debug, level = "debug"))]
    pub(super) async fn unfit(
        &self,
        claim: &Claim,
        opened: Opened<'_>,
        session: &Session,
        e: &ModelError,
    ) -> Result<(), BackendError> {
        let Opened { turn, thread, start } = opened;
        let mut events = turn.failed(&claim.session, start, Some(e));
        let why = "The grader's model could not be called, before it gave a grade.";
        let (stopped, verdict) = abandoned(turn, session, thread, StopReason::RetriesExhausted {}, why);
        events.extend(stopped);
        self.commit(claim, StepEnd::Done, &batch(Vec::new(), Vec::new(), events), verdict.as_ref()).await?;
        Ok(())
    }
}
