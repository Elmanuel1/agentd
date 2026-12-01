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

#[cfg(test)]
mod tests {
    use super::*;

    const KEYS: &str = "k1:000102030405060708090a0b0c0d0e0f";

    fn work(template: Option<&str>) -> Result<WorkConfig, ConfigError> {
        WorkConfig::from_lookup(&|var: &str| match var {
            "AGENTD_API_BASE_URL" => Some("http://agentd:8080".to_owned()),
            "AGENTD_WORK_TOKEN_KEYS" => Some(KEYS.to_owned()),
            "AGENTD_PROXY_URL_TEMPLATE" => template.map(str::to_owned),
            _ => None,
        })
    }

    fn expected(proxy_url: ProxyUrl) -> WorkConfig {
        let work_tokens = KeyRing::parse(KEYS).unwrap();
        WorkConfig { api_base_url: "http://agentd:8080".into(), work_tokens, proxy_url }
    }

    #[test]
    fn the_proxy_url_template_defaults_and_must_name_the_workspace_and_the_environment() {
        assert_eq!(work(None).unwrap(), expected(ProxyUrl::default()));
        assert_eq!(work(Some("")).unwrap(), expected(ProxyUrl::default()));
        let template = "http://{workspace}-{environment}.proxies:3128";
        assert_eq!(work(Some(template)).unwrap(), expected(ProxyUrl::parse(template).unwrap()));
        assert_eq!(work(Some("http://proxy:8080")).unwrap_err().var, "AGENTD_PROXY_URL_TEMPLATE");
    }
}
