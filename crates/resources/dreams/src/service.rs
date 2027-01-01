//! The dream loop: propose → review gate → promote (write version) or drop.
//!
//! The gate GATES VERSION CREATION — a rejected candidate writes nothing and
//! `latest` never moves. A promoted candidate writes a version through the
//! memory service (create at a fresh path, update at an existing one), so
//! the next session that resolves `latest` adopts it. That adoption is the
//! promotion; there is no second pointer.

use std::sync::Arc;

use async_trait::async_trait;
use memory::service::MemoriesService;
use shared::limits::required;
use shared::metadata::MetadataPolicy;
use shared::ports::{ScheduleSpec, SchedulerPort, TenantRef};
use shared::schedule::{CronKind, CronSchedule};
use shared::{ApiError, AuthContext, Timestamp};

use crate::fire::target;
use crate::store::{DreamsStore, StoreError};
use crate::types::{Candidate, CreateDreamRequest, Dream, DreamId, DreamRun, DreamStatus, DreamTag, Verdict};

mod firing;

/// Generates candidate memories from recent activity. The LLM implementation
/// lives in `engine`; tests use deterministic fakes.
#[async_trait]
pub trait Proposer: Send + Sync {
    /// Propose candidates for one dream firing.
    async fn propose(&self, ctx: &AuthContext, dream: &Dream) -> Result<Vec<Candidate>, ApiError>;
}

/// Judges one candidate against the live memory (evidence·conflict·novelty).
/// LLM implementation in `engine`; deterministic fakes in tests.
#[async_trait]
pub trait ReviewGate: Send + Sync {
    /// Review a candidate. `live_content` is the current `latest` content at
    /// the candidate's path (None when the path is empty).
    async fn review(
        &self,
        ctx: &AuthContext,
        candidate: &Candidate,
        live_content: Option<&str>,
    ) -> Result<Verdict, ApiError>;
}

/// Dream service.
pub struct DreamsService {
    store: Arc<dyn DreamsStore>,
    memories: Arc<MemoriesService>,
    proposer: Arc<dyn Proposer>,
    gate: Arc<dyn ReviewGate>,
    scheduler: Arc<dyn SchedulerPort>,
}

impl std::fmt::Debug for DreamsService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DreamsService").finish_non_exhaustive()
    }
}

impl DreamsService {
    /// Build the service.
    pub fn new(
        store: Arc<dyn DreamsStore>,
        memories: Arc<MemoriesService>,
        proposer: Arc<dyn Proposer>,
        gate: Arc<dyn ReviewGate>,
        scheduler: Arc<dyn SchedulerPort>,
    ) -> Self {
        Self { store, memories, proposer, gate, scheduler }
    }

    /// `POST /v1/dreams`.
    #[tracing::instrument(skip_all, name = "dreams.service::create", err(Debug, level = "debug"))]
    pub async fn create(&self, ctx: &AuthContext, req: CreateDreamRequest) -> Result<Dream, ApiError> {
        let name = required("name", req.name)?;
        let memory_store_id = required("memory_store_id", req.memory_store_id)?;
        let schedule = required("schedule", req.schedule)?;
        req.metadata.validate(MetadataPolicy::capped())?;
        // Validate cron + tz through the shared engine.
        CronSchedule {
            kind: CronKind::Cron,
            expression: schedule.expression.clone(),
            timezone: schedule.timezone.clone(),
        }
        .compile()
        .map_err(|e| ApiError::invalid_request(format!("schedule: {e}")))?;
        // The curated store must exist in this workspace.
        self.memories.get_store(ctx, &memory_store_id).await?;
        let now = Timestamp::now();
        let dream = Dream {
            created_at: now,
            id: DreamId::generate(),
            memory_store_id,
            metadata: req.metadata,
            name,
            schedule,
            status: DreamStatus::Active,
            tag: DreamTag::Dream,
            updated_at: now,
        };
        self.store.insert(&ctx.workspace, dream.clone()).await.map_err(map_store)?;
        self.scheduler
            .upsert(ScheduleSpec {
                cron: dream.schedule.expression.clone(),
                timezone: dream.schedule.timezone.clone(),
                target: target(&dream.id),
                tenant: TenantRef::of(ctx),
            })
            .await
            .map_err(|e| ApiError::internal(e.to_string()))?;
        Ok(dream)
    }

    /// `GET /v1/dreams/{id}`.
    #[tracing::instrument(skip_all, name = "dreams.service::get", err(Debug, level = "debug"))]
    pub async fn get(&self, ctx: &AuthContext, raw_id: &str) -> Result<Dream, ApiError> {
        let id = parse_id(raw_id)?;
        self.store.get(&ctx.workspace, &id).await.map_err(map_store)
    }

    /// `GET /v1/dreams`.
    #[tracing::instrument(skip_all, name = "dreams.service::list", err(Debug, level = "debug"))]
    pub async fn list(&self, ctx: &AuthContext) -> Result<Vec<Dream>, ApiError> {
        self.store.list(&ctx.workspace).await.map_err(map_store)
    }

    /// `GET /v1/dreams/{id}/runs`.
    #[tracing::instrument(skip_all, name = "dreams.service::runs", err(Debug, level = "debug"))]
    pub async fn runs(&self, ctx: &AuthContext, raw_id: &str) -> Result<Vec<DreamRun>, ApiError> {
        let id = parse_id(raw_id)?;
        self.store.runs(&ctx.workspace, &id).await.map_err(map_store)
    }

    /// `POST /v1/dreams/{id}/pause`.
    #[tracing::instrument(skip_all, name = "dreams.service::pause", err(Debug, level = "debug"))]
    pub async fn pause(&self, ctx: &AuthContext, raw_id: &str) -> Result<Dream, ApiError> {
        self.set_status(ctx, raw_id, DreamStatus::Paused, true).await
    }

    /// `POST /v1/dreams/{id}/unpause`.
    #[tracing::instrument(skip_all, name = "dreams.service::unpause", err(Debug, level = "debug"))]
    pub async fn unpause(&self, ctx: &AuthContext, raw_id: &str) -> Result<Dream, ApiError> {
        self.set_status(ctx, raw_id, DreamStatus::Active, true).await
    }

    /// `POST /v1/dreams/{id}/archive` — terminal.
    #[tracing::instrument(skip_all, name = "dreams.service::archive", err(Debug, level = "debug"))]
    pub async fn archive(&self, ctx: &AuthContext, raw_id: &str) -> Result<Dream, ApiError> {
        let d = self.set_status(ctx, raw_id, DreamStatus::Archived, false).await?;
        let _ = self.scheduler.delete(&target(&d.id)).await;
        Ok(d)
    }

    async fn set_status(
        &self,
        ctx: &AuthContext,
        raw_id: &str,
        status: DreamStatus,
        guard_archived: bool,
    ) -> Result<Dream, ApiError> {
        let id = parse_id(raw_id)?;
        let mut d = self.store.get(&ctx.workspace, &id).await.map_err(map_store)?;
        if guard_archived && d.status == DreamStatus::Archived {
            return Err(ApiError::conflict_invalid_request("dream is archived and immutable"));
        }
        d.status = status;
        d.updated_at = Timestamp::now();
        self.store.replace(&ctx.workspace, d.clone()).await.map_err(map_store)?;
        let target = target(&d.id);
        match status {
            DreamStatus::Paused => {
                let _ = self.scheduler.pause(&target).await;
            }
            DreamStatus::Active => {
                let _ = self.scheduler.unpause(&target).await;
            }
            DreamStatus::Archived => {}
        }
        Ok(d)
    }
}

fn parse_id(raw: &str) -> Result<DreamId, ApiError> {
    DreamId::parse(raw).map_err(|e| ApiError::invalid_request(e.to_string()))
}

fn map_store(e: StoreError) -> ApiError {
    match e {
        StoreError::NotFound => ApiError::not_found("dream not found"),
        StoreError::Backend(m) => ApiError::internal(m.to_string()),
    }
}
