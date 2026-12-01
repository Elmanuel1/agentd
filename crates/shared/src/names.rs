//! Kubernetes names made from agentd ids. A name allows only lowercase
//! letters, digits and `-`, and agentd ids are mixed-case base62 with a `_`,
//! so two ids that differ only in case would share a lowercased name: the
//! SHA-256 suffix of the raw id keeps them apart.

use crate::WorkspaceId;
use crate::hash::content_sha256;

/// `id` lowercased with `_` turned into `-`, then `-` and the first 8 hex
/// digits of the SHA-256 of the raw `id`.
pub fn kube_name(id: &str) -> String {
    let digest = content_sha256(id.as_bytes());
    let suffix = digest.get(..8).unwrap_or_default();
    format!("{}-{suffix}", id.to_lowercase().replace('_', "-"))
}

/// The namespace of `workspace`'s proxies: `ws-` and the [`kube_name`] of its id.
pub fn workspace_namespace(workspace: &WorkspaceId) -> String {
    format!("ws-{}", kube_name(workspace.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_the_lowercased_id_and_its_hash() {
        // printf 'wrkspc_01AbC' | sha256sum: 5bca32d3…
        assert_eq!(kube_name("wrkspc_01AbC"), "wrkspc-01abc-5bca32d3");
    }

    #[test]
    fn ids_that_differ_only_in_case_get_different_names() {
        assert_eq!(kube_name("env_01Ab"), "env-01ab-d0b23021");
        assert_eq!(kube_name("env_01aB"), "env-01ab-9e6cdcfd");
    }

    #[test]
    fn a_name_holds_only_what_kubernetes_allows_within_one_label() {
        let longest = format!("wrkspc_{}", "Z".repeat(32));
        let ns = workspace_namespace(&WorkspaceId::new(longest));
        assert!(ns.len() <= 63, "{ns}");
        assert!(ns.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'), "{ns}");
    }

    #[test]
    fn a_workspace_namespace_is_ws_and_the_workspace_name() {
        assert_eq!(workspace_namespace(&WorkspaceId::new("wrkspc_01AbC")), "ws-wrkspc-01abc-5bca32d3");
    }
}
