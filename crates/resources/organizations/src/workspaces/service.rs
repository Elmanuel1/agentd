//! Workspace business logic. Workspaces are org-scoped: every operation reads
//! and writes the admin key's organization only.

use std::collections::BTreeMap;
use std::sync::Arc;

use shared::limits::{required, validate_string_len};
use shared::{AdminContext, ApiError, IdCursor, Timestamp};

use crate::workspaces::keys::WorkspaceKeys;
use crate::workspaces::requests::{CreateWorkspaceRequest, DataResidencyCreate, UpdateWorkspaceRequest};
use crate::workspaces::store::{StoreError, WorkspacesStore};
use crate::workspaces::types::{DataResidency, Workspace, WorkspaceId, WorkspaceTag};

/// The colour a workspace created without one gets.
pub const DEFAULT_COLOR: &str = "#6c5bb9";

/// Workspace service.
pub struct WorkspacesService {
    store: Arc<dyn WorkspacesStore>,
    keys: Arc<dyn WorkspaceKeys>,
}

impl std::fmt::Debug for WorkspacesService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspacesService").finish_non_exhaustive()
    }
}

fn store_error(e: StoreError) -> ApiError {
    match e {
        StoreError::NotFound => ApiError::not_found("workspace not found"),
        StoreError::Backend(e) => ApiError::internal(e.to_string()),
    }
}

/// `#` and six hex digits.
pub fn validate_color(color: &str) -> Result<(), ApiError> {
    let hex = color.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    hex.map(|_| ()).ok_or_else(|| {
        ApiError::invalid_request("display_color: String should match pattern '^#[0-9A-Fa-f]{6}$'")
    })
}

/// No tag key may start with `anthropic`.
pub fn validate_tags(tags: &BTreeMap<String, String>) -> Result<(), ApiError> {
    match tags.keys().find(|k| k.starts_with("anthropic")) {
        Some(key) => {
            Err(ApiError::invalid_request(format!("tags: key `{key}` may not begin with `anthropic`")))
        }
        None => Ok(()),
    }
}

/// The default geo must be one the workspace allows.
pub fn validate_residency(residency: &DataResidency) -> Result<(), ApiError> {
    if residency.allowed_inference_geos.allows(residency.default_inference_geo) {
        return Ok(());
    }
    Err(ApiError::invalid_request(
        "data_residency.default_inference_geo: must be one of data_residency.allowed_inference_geos",
    ))
}

fn residency(params: DataResidencyCreate) -> DataResidency {
    let defaults = DataResidency::default();
    DataResidency {
        allowed_inference_geos: params.allowed_inference_geos.unwrap_or(defaults.allowed_inference_geos),
        default_inference_geo: params.default_inference_geo.unwrap_or(defaults.default_inference_geo),
        workspace_geo: params.workspace_geo.unwrap_or(defaults.workspace_geo),
    }
}

impl WorkspacesService {
    /// Build with a store, and the keys an archive revokes.
    pub fn new(store: Arc<dyn WorkspacesStore>, keys: Arc<dyn WorkspaceKeys>) -> Self {
        Self { store, keys }
    }

    /// `POST /v1/organizations/workspaces`.
    #[tracing::instrument(
        skip_all,
        name = "organizations.workspaces::service::create",
        err(Debug, level = "debug")
    )]
    pub async fn create(
        &self,
        ctx: &AdminContext,
        req: CreateWorkspaceRequest,
    ) -> Result<Workspace, ApiError> {
        let name = required("name", req.name)?;
        validate_string_len("name", &name, 1, 255)?;
        let display_color = req.display_color.unwrap_or_else(|| DEFAULT_COLOR.to_owned());
        validate_color(&display_color)?;
        let tags = req.tags.unwrap_or_default();
        validate_tags(&tags)?;
        let data_residency = residency(req.data_residency.unwrap_or_default());
        validate_residency(&data_residency)?;
        let id = WorkspaceId::generate().to_string();
        let workspace = Workspace {
            compartment_id: id.clone(),
            id,
            tag: WorkspaceTag::Workspace,
            name,
            created_at: Timestamp::now(),
            archived_at: None,
            display_color,
            data_residency,
            tags,
            external_key_id: req.external_key_id,
        };
        self.store.insert(&ctx.org, &workspace).await.map_err(store_error)?;
        Ok(workspace)
    }

    /// `GET /v1/organizations/workspaces/{id}`.
    #[tracing::instrument(
        skip_all,
        name = "organizations.workspaces::service::get",
        err(Debug, level = "debug")
    )]
    pub async fn get(&self, ctx: &AdminContext, id: &str) -> Result<Workspace, ApiError> {
        self.store.get(&ctx.org, id).await.map_err(store_error)
    }

    /// `POST /v1/organizations/workspaces/{id}`.
    #[tracing::instrument(
        skip_all,
        name = "organizations.workspaces::service::update",
        err(Debug, level = "debug")
    )]
    pub async fn update(
        &self,
        ctx: &AdminContext,
        id: &str,
        req: UpdateWorkspaceRequest,
    ) -> Result<Workspace, ApiError> {
        let workspace = self.get(ctx, id).await?.updated(req)?;
        self.store.replace(&ctx.org, &workspace).await.map_err(store_error)?;
        Ok(workspace)
    }

    /// `POST /v1/organizations/workspaces/{id}/archive`: one-way, and every
    /// key of the workspace stops working. Archiving again returns the
    /// workspace as archived and revokes any key a failed first try left.
    #[tracing::instrument(
        skip_all,
        name = "organizations.workspaces::service::archive",
        err(Debug, level = "debug")
    )]
    pub async fn archive(&self, ctx: &AdminContext, id: &str) -> Result<Workspace, ApiError> {
        let mut workspace = self.get(ctx, id).await?;
        let now = Timestamp::now();
        if workspace.archived_at.is_none() {
            workspace.archived_at = Some(now);
            self.store.replace(&ctx.org, &workspace).await.map_err(store_error)?;
        }
        self.keys.revoke_all(&ctx.org, &workspace.id, now).await?;
        Ok(workspace)
    }

    /// `GET /v1/organizations/workspaces`: one page and whether more follow.
    #[tracing::instrument(
        skip_all,
        name = "organizations.workspaces::service::list",
        err(Debug, level = "debug")
    )]
    pub async fn list(
        &self,
        ctx: &AdminContext,
        include_archived: bool,
        cursor: &IdCursor,
    ) -> Result<(Vec<Workspace>, bool), ApiError> {
        self.store.list(&ctx.org, include_archived, cursor).await.map_err(store_error)
    }
}

#[cfg(test)]
mod tests;
