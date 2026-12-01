//! How workers reach agentd, the key ring its work tokens are signed with,
//! and where a `cloud` sandbox's egress proxy is.

use ::work::ProxyUrl;
use shared::hash::KeyRing;

use super::ConfigError;

/// The work secret's side of agentd.
#[derive(Clone, PartialEq, Eq)]
pub struct WorkConfig {
    /// `AGENTD_API_BASE_URL` (required): agentd's API as a worker reaches it,
    /// the work secret's `api_base_url`.
    pub api_base_url: String,
    /// `AGENTD_WORK_TOKEN_KEYS` (required): `<id>:<hex>,…`, the first signs
    /// work tokens and every one verifies them.
    pub work_tokens: KeyRing,
    /// `AGENTD_PROXY_URL_TEMPLATE` (default [`::work::proxy::DEFAULT_TEMPLATE`]):
    /// a `cloud` work secret's `HTTPS_PROXY`.
    pub proxy_url: ProxyUrl,
}

impl std::fmt::Debug for WorkConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkConfig")
            .field("api_base_url", &self.api_base_url)
            .field("work_tokens", &self.work_tokens)
            .field("proxy_url", &self.proxy_url)
            .finish()
    }
}

impl WorkConfig {
    pub(super) fn from_lookup(get: &impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let required = |var: &'static str, what: &str| {
            get(var)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| ConfigError { var, reason: format!("required: {what}") })
        };
        let ring = |var: &'static str| {
            KeyRing::parse(&required(var, "a key ring `<id>:<hex>,…`")?)
                .map_err(|e| ConfigError { var, reason: e.to_string() })
        };
        let proxy = "AGENTD_PROXY_URL_TEMPLATE";
        let proxy_url = get(proxy).filter(|v| !v.is_empty()).map(|t| ProxyUrl::parse(&t)).transpose();
        let proxy_url = proxy_url.map_err(|reason| ConfigError { var: proxy, reason })?.unwrap_or_default();
        Ok(Self {
            api_base_url: required("AGENTD_API_BASE_URL", "agentd's API as workers reach it")?,
            work_tokens: ring("AGENTD_WORK_TOKEN_KEYS")?,
            proxy_url,
        })
    }
}
