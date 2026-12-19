//! Webhooks: endpoints and their secrets are rows in Postgres, made with `agentd webhook-endpoints`. Their secrets
//! are sealed under the master keys `AGENTD_SECRET_KEYS`, read here whatever `AGENTD_SECRETS` names; without them
//! no endpoint can be made and no webhook is sent.

use std::time::Duration;

use shared::hash::SecretKeys;

use super::{ConfigError, number};

/// The webhook settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhooksConfig {
    /// `AGENTD_SECRET_KEYS`: what endpoint secrets are sealed under.
    pub keys: Option<SecretKeys>,
    /// `AGENTD_WEBHOOK_ENDPOINT_RELOAD_SECONDS`: how often each replica reloads the endpoints it sends to.
    pub reload: Duration,
}

/// The default reload interval.
const RELOAD_SECONDS: u64 = 300;

pub(super) fn from_lookup(get: &impl Fn(&str) -> Option<String>) -> Result<WebhooksConfig, ConfigError> {
    if get("AGENTD_WEBHOOK_ENDPOINTS").is_some() {
        let reason = "no longer read: make each endpoint with `agentd webhook-endpoints create`".into();
        return Err(ConfigError { var: "AGENTD_WEBHOOK_ENDPOINTS", reason });
    }
    let var = "AGENTD_SECRET_KEYS";
    let keys = match get(var).filter(|v| !v.trim().is_empty()) {
        None => None,
        Some(raw) => Some(SecretKeys::parse(&raw).map_err(|e| ConfigError { var, reason: e.to_string() })?),
    };
    let reload = Duration::from_secs(number(get, "AGENTD_WEBHOOK_ENDPOINT_RELOAD_SECONDS", RELOAD_SECONDS)?);
    Ok(WebhooksConfig { keys, reload })
}
