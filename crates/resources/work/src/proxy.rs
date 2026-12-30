//! The `HTTPS_PROXY` a `cloud` sandbox with a credential gets: its (workspace, environment)
//! pair's egress proxy, from a template.

use shared::WorkspaceId;
use shared::names::kube_name;

/// `AGENTD_PROXY_URL_TEMPLATE`'s default: the pair's proxy Service on Kubernetes.
pub const DEFAULT_TEMPLATE: &str = "http://proxy-{environment}.ws-{workspace}:8080";

const WORKSPACE: &str = "{workspace}";
const ENVIRONMENT: &str = "{environment}";

/// A proxy URL template naming `{workspace}` and `{environment}`, each
/// filled with its id's [`kube_name`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProxyUrl {
    template: String,
}

impl Default for ProxyUrl {
    fn default() -> Self {
        Self { template: DEFAULT_TEMPLATE.to_owned() }
    }
}

impl ProxyUrl {
    /// `template`, which must name both `{workspace}` and `{environment}`, or
    /// every pair would share one proxy.
    pub fn parse(template: &str) -> Result<Self, String> {
        match template.contains(WORKSPACE) && template.contains(ENVIRONMENT) {
            true => Ok(Self { template: template.to_owned() }),
            false => Err(format!("must name both {WORKSPACE} and {ENVIRONMENT}")),
        }
    }

    /// The URL of the proxy for `workspace` and `environment`.
    pub fn of(&self, workspace: &WorkspaceId, environment: &str) -> String {
        self.template
            .replace(WORKSPACE, &kube_name(workspace.as_str()))
            .replace(ENVIRONMENT, &kube_name(environment))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_names_the_pair_s_service_in_the_workspace_s_namespace() {
        let ws = WorkspaceId::new("wrkspc_01AbC");
        let url = ProxyUrl::default().of(&ws, "env_01Ab");
        assert_eq!(url, "http://proxy-env-01ab-d0b23021.ws-wrkspc-01abc-5bca32d3:8080");
        assert!(url.contains(&format!(".{}:", shared::names::workspace_namespace(&ws))));
    }

    #[test]
    fn a_template_fills_both_names_wherever_they_stand() {
        let url = ProxyUrl::parse("https://{workspace}--{environment}.proxies.internal").unwrap();
        assert_eq!(
            url.of(&WorkspaceId::new("wrkspc_01AbC"), "env_01aB"),
            "https://wrkspc-01abc-5bca32d3--env-01ab-9e6cdcfd.proxies.internal"
        );
    }

    #[test]
    fn a_template_missing_either_name_is_refused() {
        assert!(ProxyUrl::parse("http://proxy.{workspace}:8080").is_err());
        assert!(ProxyUrl::parse("http://proxy-{environment}:8080").is_err());
        assert!(ProxyUrl::parse("").is_err());
    }
}
