//! The tags a secret or parameter carries, and tagging an existing
//! `environment_variable` credential's secret with them, for the secrets
//! created before new ones carried them all (`agentd vault-secrets tag`).

use aws_sdk_secretsmanager::types::Tag;
use shared::WorkspaceId;
use shared::names::workspace_namespace;
use shared::ports::secrets::{SecretError, SecretKey};

use crate::AwsSecretStore;
use crate::failure::failure;

/// The tags a created secret carries: what the IAM policy's conditions and an
/// operator's inventory read.
pub(crate) fn tags(key: &SecretKey) -> Vec<Tag> {
    tag_pairs(key).map(|(k, v)| Tag::builder().key(k).value(v).build()).collect()
}

/// The same tags on a created parameter.
pub(crate) fn parameter_tags(key: &SecretKey) -> Result<Vec<aws_sdk_ssm::types::Tag>, SecretError> {
    let tags = tag_pairs(key).map(|(k, v)| aws_sdk_ssm::types::Tag::builder().key(k).value(v).build());
    tags.collect::<Result<_, _>>().map_err(|e| SecretError::Backend(format!("a parameter tag: {e}")))
}

fn tag_pairs(key: &SecretKey) -> impl Iterator<Item = (&str, String)> {
    let kind = key.is_environment_variable().then_some(CREDENTIAL_TYPE);
    let namespace = (WORKSPACE_NS, workspace_namespace(&WorkspaceId::new(key.workspace())));
    [("workspace", key.workspace()), ("vault", key.vault()), ("managed-by", "agentd")]
        .into_iter()
        .chain(kind)
        .map(|(k, v)| (k, v.to_owned()))
        .chain([namespace])
}

/// The tag an `environment_variable` credential's secret carries: the egress
/// swap's IAM policy reaches secrets with it and no others.
const CREDENTIAL_TYPE: (&str, &str) = ("credential_type", "environment_variable");

/// The tag holding the namespace of the workspace's proxies: their IAM role
/// reads a secret only when it equals the pod's `kubernetes-namespace`
/// session tag, which the mixed-case `workspace` tag never does.
const WORKSPACE_NS: &str = "workspace_ns";

impl AwsSecretStore {
    /// Tag `key`'s secret with every tag a created one carries, among them
    /// `credential_type` and `workspace_ns`; tagging one that already
    /// carries them changes nothing.
    pub async fn tag_as_created(&self, key: &SecretKey) -> Result<(), SecretError> {
        let name = self.secret_name(key);
        self.client
            .tag_resource()
            .secret_id(&name)
            .set_tags(Some(tags(key)))
            .send()
            .await
            .map_err(|e| failure("secretsmanager:TagResource", &name, &e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_environment_variable_secret_carries_the_credential_type_tag() {
        let key = SecretKey::new("wrkspc_01a", "vlt_01b", "cred_01c").unwrap();
        let names = |k: &SecretKey| {
            tags(k)
                .iter()
                .map(|t| format!("{}={}", t.key().unwrap_or(""), t.value().unwrap_or("")))
                .collect::<Vec<_>>()
        };
        assert!(!names(&key).iter().any(|t| t.starts_with("credential_type")));
        let tagged = names(&key.environment_variable());
        assert!(tagged.contains(&"credential_type=environment_variable".to_owned()), "{tagged:?}");
    }

    #[test]
    fn tags_name_the_workspace_its_namespace_the_vault_and_owner() {
        let key = SecretKey::new("wrkspc_01a", "vlt_01b", "cred_01c").unwrap();
        let tags: Vec<_> = tags(&key).into_iter().map(|t| (t.key, t.value)).collect();
        // printf 'wrkspc_01a' | sha256sum: b4db7990…
        let want = [
            ("workspace", "wrkspc_01a"),
            ("vault", "vlt_01b"),
            ("managed-by", "agentd"),
            ("workspace_ns", "ws-wrkspc-01a-b4db7990"),
        ];
        assert_eq!(tags, want.map(|(k, v)| (Some(k.to_owned()), Some(v.to_owned()))));
    }

    #[test]
    fn a_parameter_carries_the_same_tags() {
        let key = SecretKey::new("wrkspc_01a", "vlt_01b", "cred_01c").unwrap();
        let tags = parameter_tags(&key.environment_variable()).unwrap();
        let tags: Vec<_> = tags.iter().map(|t| format!("{}={}", t.key(), t.value())).collect();
        let want = [
            "workspace=wrkspc_01a",
            "vault=vlt_01b",
            "managed-by=agentd",
            "credential_type=environment_variable",
            "workspace_ns=ws-wrkspc-01a-b4db7990",
        ];
        assert_eq!(tags, want);
    }
}
