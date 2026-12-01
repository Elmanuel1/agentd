//! The tags a secret or parameter carries, and tagging an existing
//! `environment_variable` credential's secret, for the secrets created before
//! new ones carried the tag (`agentd vault-secrets tag`).

use aws_sdk_secretsmanager::types::Tag;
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

fn tag_pairs(key: &SecretKey) -> impl Iterator<Item = (&str, &str)> {
    let kind = key.is_environment_variable().then_some(CREDENTIAL_TYPE);
    [("workspace", key.workspace()), ("vault", key.vault()), ("managed-by", "agentd")].into_iter().chain(kind)
}

/// The tag an `environment_variable` credential's secret carries: the egress
/// swap's IAM policy reaches secrets with it and no others.
const CREDENTIAL_TYPE: (&str, &str) = ("credential_type", "environment_variable");

impl AwsSecretStore {
    /// Tag `key`'s secret `credential_type=environment_variable`; tagging
    /// one that already carries it changes nothing. `managed-by=agentd` goes
    /// with it, as agentd's IAM policy requires of every tag it writes.
    pub async fn tag_environment_variable(&self, key: &SecretKey) -> Result<(), SecretError> {
        let name = self.secret_name(key);
        let (k, v) = CREDENTIAL_TYPE;
        self.client
            .tag_resource()
            .secret_id(&name)
            .tags(Tag::builder().key(k).value(v).build())
            .tags(Tag::builder().key("managed-by").value("agentd").build())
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
    fn tags_name_the_workspace_vault_and_owner() {
        let key = SecretKey::new("wrkspc_01a", "vlt_01b", "cred_01c").unwrap();
        let tags: Vec<_> = tags(&key).into_iter().map(|t| (t.key, t.value)).collect();
        let want = [("workspace", "wrkspc_01a"), ("vault", "vlt_01b"), ("managed-by", "agentd")];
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
        ];
        assert_eq!(tags, want);
    }
}
