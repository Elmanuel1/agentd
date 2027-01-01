use shared::metadata::MetadataPolicy;
use shared::{ApiError, AuthContext, Pagination, Timestamp};

use super::{SessionsService, map_store, parse_id};
use crate::store::{SessionFilter, StoreError};
use crate::types::{Session, SessionStatus, UpdateSessionRequest};

impl SessionsService {
    /// `GET /v1/sessions/{id}`.
    #[tracing::instrument(skip_all, name = "sessions.service::lifecycle::get", err(Debug, level = "debug"))]
    pub async fn get(&self, ctx: &AuthContext, raw_id: &str) -> Result<Session, ApiError> {
        let id = parse_id(raw_id)?;
        self.store.get(&ctx.workspace, &id).await.map_err(map_store(&id))
    }

    /// `GET /v1/sessions`.
    #[tracing::instrument(skip_all, name = "sessions.service::lifecycle::list", err(Debug, level = "debug"))]
    pub async fn list(
        &self,
        ctx: &AuthContext,
        filter: &SessionFilter,
        page: &Pagination,
    ) -> Result<Vec<Session>, ApiError> {
        self.store.list(&ctx.workspace, filter, page).await.map_err(|e| ApiError::internal(e.to_string()))
    }

    /// `POST /v1/sessions/{id}`. A field left out keeps its value; the agent's
    /// tools and MCP servers change only while the session is not running.
    #[tracing::instrument(
        skip_all,
        name = "sessions.service::lifecycle::update",
        err(Debug, level = "debug")
    )]
    pub async fn update(
        &self,
        ctx: &AuthContext,
        raw_id: &str,
        req: UpdateSessionRequest,
    ) -> Result<Session, ApiError> {
        let mut s = self.get(ctx, raw_id).await?;
        let read = s.clone();
        s.writable()?;
        if req.vault_ids.is_some() {
            return Err(ApiError::invalid_request("Updating vault_ids is not yet supported."));
        }
        s.title = req.title.apply_to_option(s.title);
        s.metadata = s.metadata.merged(req.metadata);
        s.metadata.validate(MetadataPolicy::unlimited_entries())?;
        if let Some(agent) = req.agent {
            if s.status == SessionStatus::Running {
                return Err(ApiError::conflict_invalid_request(
                    "cannot update the agent of a running session",
                ));
            }
            s.agent = agent.apply(s.agent)?;
        }
        s.change_budget(req.budget)?;
        s.updated_at = Timestamp::now();
        self.store.replace(&ctx.workspace, &read, s.clone(), &[]).await.map_err(map_store(&read.id))?;
        Ok(s)
    }

    /// `POST /v1/sessions/{id}/archive` — read-only afterwards.
    #[tracing::instrument(
        skip_all,
        name = "sessions.service::lifecycle::archive",
        err(Debug, level = "debug")
    )]
    pub async fn archive(&self, ctx: &AuthContext, raw_id: &str) -> Result<Session, ApiError> {
        let mut s = self.get(ctx, raw_id).await?;
        let read = s.clone();
        if s.status == SessionStatus::Running {
            // Documented race: cannot archive while running.
            return Err(ApiError::conflict_invalid_request("cannot archive a running session"));
        }
        if s.archived_at.is_none() {
            // As live: an archived session is terminated (U3).
            s.archived_at = Some(Timestamp::now());
            s.status = SessionStatus::Terminated;
            s.updated_at = Timestamp::now();
            let kind = webhooks::EventKind::SessionTerminated;
            let deliveries = [webhooks::event(ctx.org.as_str(), ctx.workspace.as_str(), kind, s.id.as_str())];
            self.store
                .replace(&ctx.workspace, &read, s.clone(), &deliveries)
                .await
                .map_err(map_store(&read.id))?;
        }
        Ok(s)
    }

    /// `DELETE /v1/sessions/{id}`: removes the session, stops its work item
    /// and deletes its events. Open streams get `session.deleted` as their
    /// last event.
    #[tracing::instrument(
        skip_all,
        name = "sessions.service::lifecycle::delete",
        err(Debug, level = "debug")
    )]
    pub async fn delete(&self, ctx: &AuthContext, raw_id: &str) -> Result<Session, ApiError> {
        let id = parse_id(raw_id)?;
        let deleted = self.store.delete(&ctx.workspace, &id).await.map_err(|e| match e {
            StoreError::Conflict => ApiError::conflict_invalid_request("cannot delete a running session"),
            e => map_store(&id)(e),
        })?;
        // The session is gone, so no API reaches events left behind: they
        // are logged, not raised.
        if let Err(e) = self.events.delete_events_of(&[(ctx.workspace.clone(), id.clone())]).await {
            tracing::error!(session = %id, error = %e, "sessions: could not delete a deleted session's events");
        }
        Ok(deleted)
    }
}
