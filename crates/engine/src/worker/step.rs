//! One step of a thread: read the session's log, call the model once for the
//! thread with no transaction open, and commit what the reply leads to. The
//! session's own step (`session.rs`) takes the client's events and starts the
//! threads, so a session's threads step at the same time.

use sessions::events::{Event, EventId, SessionEvent, SpanEvent, StopReason};
use sessions::steps::{Claim, StepEnd};
use sessions::store::StoreError;
use sessions::types::SessionStatus;
use shared::BackendError;
use shared::route::route;
use shared::tenancy::RUNTIME_QUEUE;

use super::Loop;
use super::compact::Opened;
use super::cutoff::stop_cut_off;
use super::fit::Log;
use super::reply::{Call, Prior, led};
use super::rubrics;
use super::settle::settle;
use super::stall::abandoned;
use super::status::{arrived_for, busy, held};
use super::take::{Taken, cut_off, is_interrupt, take};
use super::turn::{batch, opening, thread_idle};
use super::usage::{over_budget, provider, spent};
use crate::model::{ModelError, StopKind};
use crate::turn::compact::checkpoint;
use crate::turn::compact::previous::previous_call;
use crate::turn::history::{Kept, Unanswered, continuations, continued_text, thread_events};
use crate::turn::sent;

impl Loop {
    /// Run `claim`'s step; a step that fails goes back on the queue for a
    /// retry after a pause.
    pub(super) async fn step(&self, claim: Claim) {
        crate::metrics::claimed(claim.waited_ms);
        let Err(e) = self.kept(&claim, self.run(&claim)).await else { return };
        tracing::warn!(session = %claim.session, error = %e, "loop: the step failed; it runs again");
        if let Err(e) = self.stores.steps.defer(&claim, 5).await {
            tracing::warn!(session = %claim.session, error = %e, "loop: could not release the step");
        }
    }

    async fn run(&self, claim: &Claim) -> Result<(), BackendError> {
        let (ws, id) = (&claim.workspace, &claim.session);
        let session = match self.stores.sessions.get(ws, id).await {
            Ok(session) => session,
            // Gone: its step goes too, should a commit have left one behind.
            Err(StoreError::NotFound) => {
                self.commit(claim, StepEnd::Done, &batch(Vec::new(), Vec::new(), Vec::new()), None).await?;
                return Ok(());
            }
            Err(e) => return Err(BackendError::new(e)),
        };
        let read = self.read(claim).await?;
        crate::metrics::read(read.len());
        let kept: Kept = read.iter().filter_map(|(e, k)| Some((e.id.clone(), k.clone()?))).collect();
        let log: Vec<Event> = read.into_iter().map(|(e, _)| e).collect();
        let queue = self.stores.work.queue_of(ws, id.as_str()).await.map_err(BackendError::new)?;
        let cloud = queue.is_none_or(|q| q == RUNTIME_QUEUE);
        let idle = session.status == SessionStatus::Idle;
        let rubrics = rubrics::read(&self.stores.files, ws, &log).await?;
        let step = take(&log, &session, cloud, &rubrics, &kept, claim.thread.as_ref());
        if claim.thread.is_none() {
            return self.session_step(claim, session, &log, step).await;
        }
        let mine = claim.thread.as_ref() == Some(&step.thread.id);
        // An interrupt the session's step has still to take, which answers the open calls, or one
        // it took: the thread runs nothing until the client sends more.
        let stopping = log.iter().any(|e| e.processed_at.is_none() && is_interrupt(e));
        let stopped = step.history.halted || held(&step.read, &step.thread);
        let runs = mine && !stopping && !stopped;
        if runs && step.history.unanswered.iter().any(Unanswered::for_loop) {
            return self.call_mcp(claim, session, step).await;
        }
        let Taken { taken, arrived, answers, thread, history, took, read, .. } = step;
        let turn = thread.turn();
        // Nothing for this thread now (its work is done, its turn stopped, or it is gone, as a
        // grader after its round): the session's step decides what follows.
        if !runs || !history.awaits_model() || session.status != SessionStatus::Running {
            // A reply that landed after the interrupt: its calls do not run.
            let closed = match mine && stopped && !stopping {
                true => cut_off(&turn, &history, &read),
                false => Vec::new(),
            };
            // A session step that read the log before this thread's last
            // commit may have started it again: it idles once more, as after
            // the results that close its calls.
            let idles = mine && !stopping && (busy(&read, &thread.id) || !closed.is_empty());
            let again = idles.then(|| {
                let event_ids: Vec<EventId> =
                    history.unanswered.iter().filter_map(|u| EventId::parse(&u.id).ok()).collect();
                let stop = match stopped || event_ids.is_empty() {
                    true => StopReason::EndTurn {},
                    false => StopReason::RequiresAction { event_ids },
                };
                turn.lifecycle(thread_idle(&turn, stop))
            });
            let mut events = answers;
            events.extend(closed);
            events.extend(again);
            self.commit(claim, StepEnd::Done, &batch(taken, Vec::new(), events), None).await?;
            return Ok(());
        }
        let before = self.calls(claim).await?.cost;
        if over_budget(&session, before) {
            let why = "The grader stopped on the session's budget before it gave a grade.";
            let (stopped, verdict) = abandoned(&turn, &session, &thread, StopReason::BudgetReached {}, why);
            let mut events = answers;
            events.extend(stopped);
            self.commit(claim, StepEnd::Done, &batch(taken, Vec::new(), events), verdict.as_ref()).await?;
            return Ok(());
        }
        let agent = thread.agent.clone();
        let model = &agent.config.model.id;
        let provider = provider(model);
        if !self.admitted(claim, provider).await? {
            return Ok(());
        }
        let mut servers = self.stores.mcp.servers(ws, &session, &agent, &read).await?;
        let errors = servers.connect(idle).await?;
        if servers.deferred() {
            return self.defer_refresh(claim).await;
        }
        let errors = errors.into_iter().map(|error| turn.event(SessionEvent::Error { error }));
        let mut history = history;
        let fit = self.fit(&thread, &Log { read: &read, kept: &kept, rubrics: &rubrics }, &mut history).await;
        let start = turn.event(SpanEvent::ModelRequestStart {});
        let start_id = start.id.clone();
        let mut running = Vec::new();
        let ongoing =
            thread.grading.as_ref().map(|o| SpanEvent::OutcomeEvaluationOngoing { outcome_id: o.id.clone() });
        running.extend(ongoing.map(|span| Event { session_thread_id: None, ..turn.event(span) }));
        let mut opening =
            opening(taken, arrived, running, answers.into_iter().chain(errors).chain([start]).collect());
        let beside = match fit {
            Ok(Some(_)) => checkpoint::attempt(model),
            _ => sent::beside(&took, model),
        };
        opening.engine.push((start_id.clone(), beside));
        let mut watch = self.watch(claim, &log);
        if watch.stopped().await.map_err(BackendError::new)? {
            return self.stand_down(claim).await;
        }
        if !self.write(claim, &opening, None).await? {
            return Ok(());
        }
        let opened = Opened { turn: &turn, thread: &thread, start: &start_id };
        match fit {
            Err(e) => return self.unfit(claim, opened, &session, &e).await,
            Ok(Some(c)) => return self.compact(claim, session, opened, c, &servers.tools(), &watch).await,
            Ok(None) => {}
        }
        let scope = (!thread.primary).then(|| thread.id.clone());
        let own = checkpoint::uncovered(&thread_events(&read, scope.as_ref()), &kept);
        let own = sent::as_sent(&own, &kept);
        let (tools, mut request) =
            self.request(ws, &session, &thread, history.messages, &servers.tools()).await;
        request.previous = previous_call(&own, &kept, model);
        let answer = tokio::select! {
            answer = self.models.retry.call(self.models.client.as_ref(), request) => Ok(answer),
            () = watch.interrupted() => Err(()),
        };
        let failed = |e: Option<&ModelError>| turn.failed(id, &start_id, e);
        let mut verdict = None;
        let (done, end) = match answer {
            // As on live: the call's end, then the interrupt, then the idle.
            // The session's step takes the interrupt and idles the session.
            Err(()) => {
                let idle = turn.lifecycle(thread_idle(&turn, StopReason::EndTurn {}));
                (batch(Vec::new(), failed(None), vec![idle]), StepEnd::Done)
            }
            Ok(Err(e)) => {
                let mut events = failed(Some(&e));
                let why = "The grader's model calls failed after every retry, before it gave a grade.";
                let (stopped, v) = abandoned(&turn, &session, &thread, StopReason::RetriesExhausted {}, why);
                events.extend(stopped);
                verdict = v;
                (batch(Vec::new(), Vec::new(), events), StepEnd::Done)
            }
            Ok(Ok(reply)) => {
                let (usage, _) = spent(&reply);
                if let Err(e) = self.models.budget.spend(provider, usage.input_tokens).await {
                    tracing::warn!(session = %id, error = %e, "loop: could not count the call's tokens");
                }
                let later = self.stores.log.unprocessed_events(ws, id).await.map_err(BackendError::new)?;
                let more = arrived_for(&thread, &log, &later);
                let continued = continuations(&own, &kept);
                let continues = continued < self.models.continuations;
                let prior = Prior { earlier: continued_text(&own, &kept), kept: &kept };
                let call = Call {
                    turn: &turn,
                    start: &start_id,
                    tools: &tools,
                    // The grader's built-in calls never idle the session (L-5).
                    cloud: cloud || thread.grading.is_some(),
                    more,
                    session: &session,
                    log: &read,
                    grading: thread.grading.as_ref(),
                    show_thinking: self.models.summarized_thinking,
                    continues,
                    earlier: &prior.earlier,
                };
                let mut out = led(&call, &reply);
                if reply.stop == StopKind::ContextFull {
                    let api = route(model).map(|r| r.api(model));
                    tracing::info!(session = %id, thread = %thread.id, model = %model, api, "loop: a reply filled the context window");
                }
                match reply.cut_off() && !continues {
                    true => stop_cut_off(&mut out, &opened, &session, &reply, continued),
                    false => settle(&mut out, &turn, &thread, &session, &read, &reply, &prior),
                }
                let mut done = batch(Vec::new(), Vec::new(), out.events);
                done.engine = out.engine;
                verdict = out.evaluation;
                (done, out.end)
            }
        };
        self.commit(claim, end, &done, verdict.as_ref()).await?;
        Ok(())
    }
}
