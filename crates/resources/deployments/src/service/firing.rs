//! The fire path: a scheduled tick (`crate::fire::DeploymentFire`) and a
//! manual `/run`, each recorded as a run.

use chrono::Utc;
use shared::ports::ScheduleChange;
use shared::{ApiError, AuthContext, Timestamp};

use super::{DeploymentsService, map_store, parse_id};
use crate::fire::target;
use crate::run_error::{Applied, apply_run_error, classify_fire_error};
use crate::types::{
    Deployment, DeploymentRun, DeploymentRunId, DeploymentRunTag, DeploymentStatus, TriggerContext,
};

impl DeploymentsService {
    /// `POST /v1/deployments/{id}/run`: a manual fire, allowed while paused.
    #[tracing::instrument(
        skip_all,
        name = "deployments.service::firing::run_manual",
        err(Debug, level = "debug")
    )]
    pub async fn run_manual(&self, ctx: &AuthContext, raw_id: &str) -> Result<DeploymentRun, ApiError> {
        let id = parse_id(raw_id)?;
        let d = self.store.get(&ctx.workspace, &id).await.map_err(map_store)?;
        if d.status == DeploymentStatus::Archived {
            return Err(ApiError::conflict_invalid_request("cannot run an archived deployment"));
        }
        self.fire(ctx, d, TriggerContext::Manual {}).await
    }

    /// The scheduled fire path: [`crate::fire::DeploymentFire`] and `/internal/fire`.
    ///
    /// Contract: business failures are RECORDED (error run) and returned as
    /// success. A repeat of the same tick makes no second run or session.
    /// Paused/archived scheduled ticks are dropped silently (paused
    /// suppresses scheduled fires only).
    #[tracing::instrument(
        skip_all,
        name = "deployments.service::firing::fire_scheduled",
        err(Debug, level = "debug")
    )]
    pub async fn fire_scheduled(
        &self,
        ctx: &AuthContext,
        raw_id: &str,
        scheduled_at: Timestamp,
    ) -> Result<Option<DeploymentRun>, ApiError> {
        let id = parse_id(raw_id)?;
        let d = self.store.get(&ctx.workspace, &id).await.map_err(map_store)?;
        match d.status {
            DeploymentStatus::Paused | DeploymentStatus::Archived => Ok(None),
            DeploymentStatus::Active => {
                let run = self.fire(ctx, d, TriggerContext::Schedule { scheduled_at }).await?;
                Ok(Some(run))
            }
        }
    }

    /// `GET /v1/deployment_runs?deployment_id=…&has_error=…`.
    #[tracing::instrument(skip_all, name = "deployments.service::firing::runs", err(Debug, level = "debug"))]
    pub async fn runs(
        &self,
        ctx: &AuthContext,
        raw_deployment_id: &str,
        has_error: Option<bool>,
    ) -> Result<Vec<DeploymentRun>, ApiError> {
        let id = parse_id(raw_deployment_id)?;
        self.store.runs(&ctx.workspace, &id, has_error).await.map_err(map_store)
    }

    /// One fire: freeze → create session → record run. Business failures
    /// become error runs; `agent_archived` additionally auto-archives. An
    /// archived deployment keeps its run and is not written.
    #[tracing::instrument(skip_all, name = "deployments.service::firing::fire", err(Debug, level = "debug"))]
    async fn fire(
        &self,
        ctx: &AuthContext,
        d: Deployment,
        trigger: TriggerContext,
    ) -> Result<DeploymentRun, ApiError> {
        // A scheduled fire may run again after a stop (the fire queue retries
        // it), so its run and session ids come from the fire itself: the
        // second attempt finds what the first made.
        let key = match &trigger {
            TriggerContext::Schedule { scheduled_at } => {
                Some(format!("{}@{}", d.id.as_str(), scheduled_at.to_wire()))
            }
            TriggerContext::Manual {} => None,
        };
        let outcome = self.deps.create_session(ctx, &d, key.as_deref()).await;
        let (session_id, error) = match outcome {
            Ok(sid) => (Some(sid), None),
            Err(e) => (None, Some(classify_fire_error(&e))),
        };
        let run = DeploymentRun {
            agent: d.agent.clone(),
            created_at: Timestamp::now(),
            deployment_id: d.id.clone(),
            error: error.clone(),
            id: key.as_deref().map_or_else(DeploymentRunId::generate, DeploymentRunId::derived),
            session_id,
            trigger_context: trigger.clone(),
            tag: DeploymentRunTag::DeploymentRun,
        };
        self.store.push_run(&ctx.workspace, run.clone()).await.map_err(map_store)?;
        self.rewrite(ctx, d, |d| {
            if d.status == DeploymentStatus::Archived {
                return Ok(None);
            }
            if let TriggerContext::Schedule { scheduled_at } = &trigger {
                d.schedule.last_run_at = Some(*scheduled_at);
                let _ = d.schedule.refresh_upcoming(Utc::now());
            }
            Ok(match error.as_ref().map(|e| apply_run_error(d, e)) {
                Some(Applied::Archive) => Some(ScheduleChange::Delete { target: target(&d.id) }),
                Some(Applied::Pause) => Some(ScheduleChange::Pause { target: target(&d.id) }),
                Some(Applied::Keep) | None => None,
            })
        })
        .await?;
        Ok(run)
    }
}
