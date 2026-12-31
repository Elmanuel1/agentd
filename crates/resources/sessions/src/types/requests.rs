use serde::Deserialize;
use shared::{Metadata, MetadataPatch, Patch};

use super::{AgentRefInput, AgentUpdate, Budget, SessionId, SessionResourceInput};
use crate::events::UserEvent;

/// `POST /v1/sessions` body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateSessionRequest {
    /// Required.
    pub agent: Option<AgentRefInput>,
    /// Required.
    pub environment_id: Option<String>,
    /// Optional.
    pub title: Option<String>,
    /// Optional.
    #[serde(default)]
    pub resources: Vec<SessionResourceInput>,
    /// Optional.
    #[serde(default)]
    pub vault_ids: Vec<String>,
    /// Optional.
    #[serde(default)]
    pub metadata: Metadata,
    /// Optional spending limit.
    #[serde(default)]
    pub budget: Option<Budget>,
    /// Events queued as the session's first input (`user.message`,
    /// `user.define_outcome`).
    #[serde(default)]
    pub initial_events: Vec<UserEvent>,
    /// Set by a deployment fire; never read from the wire.
    #[serde(skip)]
    pub deployment_id: Option<String>,
    /// The id a repeatable create gives the session (a deployment fire's);
    /// never read from the wire.
    #[serde(skip)]
    pub id: Option<SessionId>,
    /// The user profile the request's header names; never read from the body.
    #[serde(skip)]
    pub user_profile_id: Option<String>,
}

/// `POST /v1/sessions/{id}` body: a field left out keeps its value.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateSessionRequest {
    /// Replace or clear the title.
    #[serde(default)]
    pub title: Patch<String>,
    /// Merge: strings upsert, `null` removes; `null` for the whole map clears it.
    #[serde(default)]
    pub metadata: Patch<MetadataPatch>,
    /// Change the session's agent.
    #[serde(default)]
    pub agent: Option<AgentUpdate>,
    /// Replace or remove the spending limit.
    #[serde(default)]
    pub budget: Patch<Budget>,
    /// Not yet supported (live rejects it).
    #[serde(default)]
    pub vault_ids: Option<Vec<String>>,
}
