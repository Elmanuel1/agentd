use shared::limits::required;
use shared::metadata::MetadataPolicy;
use shared::{ApiError, AuthContext, Timestamp, Usage};

use super::egress::{FireRefusal, check_mcp_egress};
use super::events::{queued, validate_sendable};
use super::{SessionsService, map_store, not_found};
use crate::events::{EventPayload, UserEvent};
use crate::store::StoreError;
use crate::types::{
    AgentRefInput, CreateSessionRequest, Session, SessionId, SessionStatus, SessionTag, Stats,
    check_budgetable,
};

impl SessionsService {
    /// `POST /v1/sessions`. `initial_events` are queued as the first input,
    /// in the session's insert, and the session starts `running` on them.
    #[tracing::instrument(skip_all, name = "sessions.service::create::create", err(Debug, level = "debug"))]
    pub async fn create(&self, ctx: &AuthContext, req: CreateSessionRequest) -> Result<Session, ApiError> {
        self.create_fired(ctx, req).await.map_err(FireRefusal::into_api)
    }

    /// [`Self::create`], refusing a deployment's session whose agent names an
    /// MCP host the environment blocks (MC-18) as its own case.
    #[tracing::instrument(
        skip_all,
        name = "sessions.service::create::create_fired",
        err(Debug, level = "debug")
    )]
    pub async fn create_fired(
        &self,
        ctx: &AuthContext,
        req: CreateSessionRequest,
    ) -> Result<Session, FireRefusal> {
        let agent_ref = required("agent", req.agent)?;
        let environment_id = required("environment_id", req.environment_id)?;
        // Sessions do NOT cap metadata entries (live divergence) but key and
        // value length rules still apply.
        req.metadata.validate(MetadataPolicy::unlimited_entries())?;
        if let Some(i) = req
            .initial_events
            .iter()
            .position(|e| !matches!(e, UserEvent::Message { .. } | UserEvent::DefineOutcome { .. }))
        {
            return Err(ApiError::invalid_request(format!(
                "initial_events.{i}: only user.message and user.define_outcome events are allowed"
            ))
            .into());
        }
        if let Some(budget) = &req.budget {
            budget.max_minor_units()?;
        }
        let initial: Vec<EventPayload> = req.initial_events.into_iter().map(EventPayload::User).collect();
        validate_sendable("initial_events", &initial)?;
        let requested = req.id.is_some();
        if let Some(made) = self.made(ctx, req.id.as_ref()).await? {
            return Ok(made);
        }
        let mut agent = self.deps.resolve_agent(ctx, agent_ref.id(), agent_ref.version()).await?;
        if let AgentRefInput::Tagged(overrides) = agent_ref {
            agent = overrides.apply(agent, &self.catalog)?;
        }
        if req.budget.is_some() {
            shared::prices::reads::first().await;
            check_budgetable(&agent)?;
        }
        let environment = self.deps.resolve_environment(ctx, &environment_id).await?;
        if req.deployment_id.is_some() {
            check_mcp_egress(&agent, &environment)?;
        }
        self.deps.check_vaults(ctx, &req.vault_ids).await?;
        if let Some(id) = &req.user_profile_id {
            self.deps.check_user_profile(ctx, id).await?;
        }
        let initial = queued(initial);
        let now = Timestamp::now();
        let session = Session {
            agent,
            archived_at: None,
            budget: req.budget,
            created_at: now,
            environment_id,
            id: req.id.unwrap_or_else(SessionId::generate),
            metadata: req.metadata,
            outcome_evaluations: vec![],
            resources: req.resources.into_iter().map(|r| r.into_resource(now)).collect(),
            stats: Stats::default(),
            status: match initial.is_empty() {
                true => SessionStatus::Idle,
                false => SessionStatus::Running,
            },
            title: req.title,
            tag: SessionTag::Session,
            updated_at: now,
            usage: Usage::default(),
            vault_ids: req.vault_ids,
            deployment_id: req.deployment_id,
            user_profile_id: req.user_profile_id,
        };
        self.queue_work(ctx, &session, &environment).await?;
        match self.store.insert(&ctx.workspace, session.clone(), &initial).await {
            Ok(()) => Ok(session),
            // An overlapping create of the same requested id inserted first,
            // with its initial events: the work item is that session's, so it
            // stays queued (DS-20).
            Err(StoreError::Conflict) if requested => {
                self.made(ctx, Some(&session.id)).await?.ok_or_else(|| not_found(session.id.as_str()).into())
            }
            Err(e) => {
                self.end_work(&ctx.workspace, &session.id).await;
                Err(map_store(&session.id)(e).into())
            }
        }
    }

    async fn made(&self, ctx: &AuthContext, id: Option<&SessionId>) -> Result<Option<Session>, ApiError> {
        let Some(id) = id else { return Ok(None) };
        match self.store.get(&ctx.workspace, id).await {
            Ok(session) => Ok(Some(session)),
            Err(StoreError::NotFound) => Ok(None),
            Err(e) => Err(map_store(id)(e)),
        }
    }
}
