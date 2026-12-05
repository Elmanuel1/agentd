//! What a session grants the worker serving it, read from the session: the
//! files it mounts, its agents' skills, the memory stores it attaches and
//! how, and the `environment_variable` credentials of its vaults. Each read
//! is one session read; the credentials add one read of the vaults'
//! credential rows and never a secret.

use agents::types::{Multiagent, RosterMember};
use std::sync::Arc;

use agents::AgentSnapshot;
use files::NativeSessionFiles;
use sessions::SessionsStore;
use sessions::types::{MemoryAccess, Session, SessionId, SessionResource};
use shared::{ApiError, AuthContext};
use vaults::variables::VaultCredentials;
use work::{NativeSessionVariables, Variable};

use crate::edge::reach::{Grants, NativeSessionGrants};

/// The session-side ports over the session rows and the vaults' credentials.
#[derive(Clone)]
pub struct SessionReach {
    /// Session rows.
    pub sessions: Arc<dyn SessionsStore>,
    /// The vaults' credential rows.
    pub vaults: VaultCredentials,
}

impl std::fmt::Debug for SessionReach {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionReach")
    }
}

impl SessionReach {
    #[tracing::instrument(skip_all, name = "api.session_grants::session", err(Debug, level = "debug"))]
    async fn session(&self, ctx: &AuthContext, session: &str) -> Result<Session, ApiError> {
        let not_found = || ApiError::not_found("session not found");
        let id = SessionId::parse(session).map_err(|_| not_found())?;
        self.sessions.get(&ctx.workspace, &id).await.map_err(|e| match e {
            sessions::store::StoreError::NotFound => not_found(),
            other => ApiError::internal(other.to_string()),
        })
    }
}

/// The skills of `agent` and of every agent on its roster.
fn skills(agent: &AgentSnapshot) -> Vec<String> {
    let mut out: Vec<String> = agent.config.skills.iter().map(|s| s.skill_id().to_owned()).collect();
    let Some(Multiagent::Coordinator { agents }) = &agent.config.multiagent else { return out };
    let roster = agents.iter().filter_map(|m| match m {
        RosterMember::Snapshot(roster) => Some(skills(roster)),
        _ => None,
    });
    out.extend(roster.flatten());
    out
}

impl NativeSessionGrants for SessionReach {
    #[tracing::instrument(skip_all, name = "api.session_grants::grants", err(Debug, level = "debug"))]
    async fn grants(&self, ctx: &AuthContext, session: &str) -> Result<Grants, ApiError> {
        let s = self.session(ctx, session).await?;
        let memory_stores = s
            .resources
            .iter()
            .filter_map(|r| match r {
                SessionResource::MemoryStore { memory_store_id, access, .. } => {
                    Some((memory_store_id.clone(), *access != Some(MemoryAccess::ReadOnly)))
                }
                _ => None,
            })
            .collect();
        Ok(Grants { skills: skills(&s.agent), memory_stores })
    }
}

impl NativeSessionFiles for SessionReach {
    #[tracing::instrument(skip_all, name = "api.session_grants::mounts", err(Debug, level = "debug"))]
    async fn mounts(&self, ctx: &AuthContext, session: &str) -> Result<Vec<String>, ApiError> {
        let s = self.session(ctx, session).await?;
        Ok(s.resources
            .iter()
            .filter_map(|r| match r {
                SessionResource::File { file_id, .. } => Some(file_id.clone()),
                _ => None,
            })
            .collect())
    }
}

impl NativeSessionVariables for SessionReach {
    #[tracing::instrument(skip_all, name = "api.session_grants::variables", err(Debug, level = "debug"))]
    async fn variables(&self, ctx: &AuthContext, session: &str) -> Result<Vec<Variable>, ApiError> {
        let s = self.session(ctx, session).await?;
        let listed = self.vaults.environment_credentials(&ctx.workspace, &s.vault_ids).await?;
        Ok(listed.into_iter().map(|c| Variable { name: c.name, credential: c.credential_id }).collect())
    }
}
