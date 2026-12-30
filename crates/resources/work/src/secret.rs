//! A work secret's `environment_variables`: for a `cloud` session, one entry
//! per unarchived `environment_variable` credential in its vaults, named by
//! its `secret_name` and set to its placeholder, never its value, and, when it
//! has any, `HTTPS_PROXY`, its pair's egress proxy, which swaps a placeholder
//! for the value; for a `self_hosted` session, none, as on live.

use shared::ports::BoxFuture;
use std::collections::BTreeMap;
use std::future::Future;

use shared::{ApiError, AuthContext};

use crate::proxy::ProxyUrl;

/// Every placeholder starts with this, then the credential's id.
pub const PLACEHOLDER_PREFIX: &str = "agentd-ph-";
/// The variable naming a `cloud` sandbox's egress proxy.
pub const HTTPS_PROXY: &str = "HTTPS_PROXY";

/// One `environment_variable` credential a session's vaults hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    /// Its `secret_name`, the variable the sandbox sees.
    pub name: String,
    /// Its id.
    pub credential: String,
}

/// What the work API asks of sessions and vaults.
pub trait SessionVariables: Send + Sync {
    /// The unarchived `environment_variable` credentials of `session`'s
    /// vaults, one per name: the first vault in its `vault_ids` wins a name.
    fn variables<'a>(
        &'a self,
        ctx: &'a AuthContext,
        session: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Variable>, ApiError>>;
}

/// What an adapter implements to provide [`SessionVariables`]; the methods are documented there.
pub trait NativeSessionVariables: Send + Sync {
    fn variables(
        &self,
        ctx: &AuthContext,
        session: &str,
    ) -> impl Future<Output = Result<Vec<Variable>, ApiError>> + Send;
}

impl<T: NativeSessionVariables> SessionVariables for T {
    fn variables<'a>(
        &'a self,
        ctx: &'a AuthContext,
        session: &'a str,
    ) -> BoxFuture<'a, Result<Vec<Variable>, ApiError>> {
        Box::pin(NativeSessionVariables::variables(self, ctx, session))
    }
}

/// Builds `environment_variables` for `cloud` hand-outs.
#[derive(Clone)]
pub struct CloudVariables {
    /// Lists a session's credentials.
    pub source: std::sync::Arc<dyn SessionVariables>,
    /// Where each (workspace, environment) pair's proxy is.
    pub proxy: ProxyUrl,
}

impl std::fmt::Debug for CloudVariables {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CloudVariables")
    }
}

impl CloudVariables {
    /// `session`'s variables, each set to its placeholder, and `HTTPS_PROXY` set
    /// to the proxy of its workspace and `environment`, over a credential of
    /// that name. A session with no credential has no placeholder to swap, so
    /// it gets no `HTTPS_PROXY` either.
    #[tracing::instrument(skip_all, name = "work.secret::of", err(Debug, level = "debug"))]
    pub async fn of(
        &self,
        ctx: &AuthContext,
        session: &str,
        environment: &str,
    ) -> Result<BTreeMap<String, String>, ApiError> {
        let listed = self.source.variables(ctx, session).await?;
        let mut out: BTreeMap<String, String> =
            listed.into_iter().map(|v| (v.name, format!("{PLACEHOLDER_PREFIX}{}", v.credential))).collect();
        if !out.is_empty() {
            out.insert(HTTPS_PROXY.to_owned(), self.proxy.of(&ctx.workspace, environment));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use shared::{OrgId, WorkspaceId};

    use super::*;

    struct Listed(Vec<Variable>);

    impl NativeSessionVariables for Listed {
        async fn variables(&self, _: &AuthContext, _: &str) -> Result<Vec<Variable>, ApiError> {
            Ok(self.0.clone())
        }
    }

    fn variable(name: &str, credential: &str) -> Variable {
        Variable { name: name.to_owned(), credential: credential.to_owned() }
    }

    fn ctx() -> AuthContext {
        AuthContext {
            org: OrgId::new("org_01"),
            workspace: WorkspaceId::new("wrkspc_01AbC"),
            api_key_id: String::new(),
        }
    }

    #[tokio::test]
    async fn each_credential_gets_its_placeholder_and_the_session_its_pair_s_proxy() {
        let listed = vec![variable("GITHUB_TOKEN", "cred_01Gh"), variable(HTTPS_PROXY, "cred_01Px")];
        let cloud = CloudVariables { source: Arc::new(Listed(listed)), proxy: ProxyUrl::default() };
        let vars = cloud.of(&ctx(), "sesn_01", "env_01Ab").await.unwrap();
        assert_eq!(vars.len(), 2);
        assert_eq!(vars["GITHUB_TOKEN"], "agentd-ph-cred_01Gh");
        assert_eq!(vars[HTTPS_PROXY], "http://proxy-env-01ab-d0b23021.ws-wrkspc-01abc-5bca32d3:8080");
    }

    #[tokio::test]
    async fn a_session_with_no_credential_gets_no_proxy() {
        let cloud = CloudVariables { source: Arc::new(Listed(vec![])), proxy: ProxyUrl::default() };
        let vars = cloud.of(&ctx(), "sesn_01", "env_01Ab").await.unwrap();
        assert!(vars.is_empty(), "{vars:?}");
    }
}
