//! What deployments need from other entities, and the trait an adapter implements to provide it.

use std::future::Future;

use agents::AgentRef;
use shared::ports::BoxFuture;
use shared::{ApiError, AuthContext};

use crate::types::Deployment;

/// What deployments need from other entities — resolved via ports so tests
/// fake them and `api` wires the real services.
pub trait DeploymentDeps: Send + Sync {
    /// Resolve an agent id (+ pinned version) to a compact ref.
    /// Errors: not found / archived (→ `agent_archived` at fire time).
    fn resolve_agent_ref<'a>(
        &'a self,
        ctx: &'a AuthContext,
        agent_id: &'a str,
        version: Option<u64>,
    ) -> BoxFuture<'a, Result<AgentRef, ApiError>>;
    /// Verify the environment is usable (→ `environment_archived`).
    fn check_environment<'a>(
        &'a self,
        ctx: &'a AuthContext,
        env_id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>>;
    /// Create a session for a fire, with its initial events; returns the
    /// session id. Called again with the same `key`, it returns the session
    /// the first call made.
    fn create_session<'a>(
        &'a self,
        ctx: &'a AuthContext,
        deployment: &'a Deployment,
        key: Option<&'a str>,
    ) -> BoxFuture<'a, Result<String, sessions::service::FireRefusal>>;
}

/// What an adapter implements to provide [`DeploymentDeps`]; the methods are documented there.
pub trait NativeDeploymentDeps: Send + Sync {
    fn resolve_agent_ref(
        &self,
        ctx: &AuthContext,
        agent_id: &str,
        version: Option<u64>,
    ) -> impl Future<Output = Result<AgentRef, ApiError>> + Send;
    fn check_environment(
        &self,
        ctx: &AuthContext,
        env_id: &str,
    ) -> impl Future<Output = Result<(), ApiError>> + Send;
    fn create_session(
        &self,
        ctx: &AuthContext,
        deployment: &Deployment,
        key: Option<&str>,
    ) -> impl Future<Output = Result<String, sessions::service::FireRefusal>> + Send;
}

impl<T: NativeDeploymentDeps> DeploymentDeps for T {
    fn resolve_agent_ref<'a>(
        &'a self,
        ctx: &'a AuthContext,
        agent_id: &'a str,
        version: Option<u64>,
    ) -> BoxFuture<'a, Result<AgentRef, ApiError>> {
        Box::pin(NativeDeploymentDeps::resolve_agent_ref(self, ctx, agent_id, version))
    }
    fn check_environment<'a>(
        &'a self,
        ctx: &'a AuthContext,
        env_id: &'a str,
    ) -> BoxFuture<'a, Result<(), ApiError>> {
        Box::pin(NativeDeploymentDeps::check_environment(self, ctx, env_id))
    }
    fn create_session<'a>(
        &'a self,
        ctx: &'a AuthContext,
        deployment: &'a Deployment,
        key: Option<&'a str>,
    ) -> BoxFuture<'a, Result<String, sessions::service::FireRefusal>> {
        Box::pin(NativeDeploymentDeps::create_session(self, ctx, deployment, key))
    }
}
