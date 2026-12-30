//! `agentd vault-secrets tag|reseal`.
//!
//! `tag` tags every `environment_variable` credential's Secrets Manager
//! secret with the tags a created one carries: `credential_type`, so that the
//! egress swap's AWS policy reaches those secrets and no others, and
//! `workspace_ns`, so that only its own workspace's proxies read it. Secrets
//! created since carry them already; tagging one twice changes nothing.
//!
//! `reseal` seals every Postgres row not under the first key of
//! `AGENTD_SECRET_KEYS` again, so that an older master key can be dropped:
//! the vault secrets when Postgres stores them, and the webhook endpoints'
//! signing secrets whenever the master keys are set.
//!
//! Neither has anything to do on the other stores: Postgres and Parameter
//! Store record the kind when they write, and the AWS stores' KMS key does
//! their encryption.

use std::process::ExitCode;
use std::sync::Arc;

use secrets_aws::{AwsSecretStore, AwsSecretsConfig};
use store_postgres::{PgSecretStore, PgVaultsStore, PgWebhookEndpointsStore, Resealed};

use super::command::as_operator;
use crate::backends::postgres::primary;
use crate::config::{Config, SecretsConfig};

/// How to call it.
pub const USAGE: &str = "usage: agentd vault-secrets tag|reseal";

/// Run `args` (the words after `agentd vault-secrets`) against `config`'s backends.
#[tracing::instrument(skip_all, name = "api.cli::vault_secrets::vault_secrets")]
pub async fn vault_secrets(config: &Config, args: &[String]) -> ExitCode {
    let (lines, code) = outcome(config, args).await;
    for line in lines {
        eprintln!("{line}");
    }
    code
}

/// What the command prints, and how it exits.
#[tracing::instrument(skip_all, name = "api.cli::vault_secrets::outcome")]
async fn outcome(config: &Config, args: &[String]) -> (Vec<String>, ExitCode) {
    let cmd = match args {
        [cmd] => cmd.as_str(),
        _ => "",
    };
    let error = |e: String| failed(format!("agentd vault-secrets: {e}"));
    match (cmd, &config.secrets) {
        ("tag", SecretsConfig::AwsSm(aws)) => as_operator(tag(config, aws)).await.map_or_else(error, |n| {
            (vec![format!("tagged {n} environment_variable secrets")], ExitCode::SUCCESS)
        }),
        ("tag", _) => (vec![NOTHING_TO_TAG.into()], ExitCode::SUCCESS),
        ("reseal", _) => {
            let vault_in_postgres = matches!(config.secrets, SecretsConfig::Postgres(_));
            let mut lines = match vault_in_postgres {
                true => vec![],
                false => vec![NOTHING_TO_RESEAL.to_owned()],
            };
            let resealed = match reseal(config).await {
                Ok(r) => r,
                Err(e) => return error(e),
            };
            let mut code = ExitCode::SUCCESS;
            for (what, r) in &resealed {
                let (more, c) = report(what, r);
                lines.extend(more);
                if c == ExitCode::FAILURE {
                    code = ExitCode::FAILURE;
                }
            }
            (lines, code)
        }
        _ => failed(format!("unknown vault-secrets command\n{USAGE}")),
    }
}

const NOTHING_TO_TAG: &str = "nothing to tag: this store records the kind when it writes";
const NOTHING_TO_RESEAL: &str = "nothing to reseal: the store's KMS key does the encryption";

fn failed(line: String) -> (Vec<String>, ExitCode) {
    (vec![line], ExitCode::FAILURE)
}

#[tracing::instrument(skip_all, name = "api.cli::vault_secrets::tag", err(Debug, level = "debug"))]
async fn tag(config: &Config, aws: &AwsSecretsConfig) -> Result<usize, String> {
    let secrets = AwsSecretStore::connect(aws).await.map_err(|e| e.to_string())?;
    let pg = primary(&config.store).await.map_err(|e| e.to_string())?;
    let vaults = PgVaultsStore::new(pg, Arc::new(secrets.clone()));
    let keys = vaults.environment_variable_secrets().await.map_err(|e| e.to_string())?;
    for key in &keys {
        secrets.tag_as_created(key).await.map_err(|e| e.to_string())?;
    }
    Ok(keys.len())
}

/// Reseal what this deployment seals under `AGENTD_SECRET_KEYS`: the vault
/// secrets when Postgres stores them, then the webhook secrets when the keys
/// are set. Nothing connects when neither is.
#[tracing::instrument(skip_all, name = "api.cli::vault_secrets::reseal", err(Debug, level = "debug"))]
async fn reseal(config: &Config) -> Result<Vec<(&'static str, Resealed)>, String> {
    let vault = match &config.secrets {
        SecretsConfig::Postgres(keys) => Some(keys),
        _ => None,
    };
    let hooks = config.webhooks.keys.as_ref();
    if vault.is_none() && hooks.is_none() {
        return Ok(vec![]);
    }
    let pg = primary(&config.store).await.map_err(|e| e.to_string())?;
    let mut done = Vec::new();
    if let Some(keys) = vault {
        let r = PgSecretStore::new(pg.clone(), keys.clone()).reseal().await.map_err(|e| e.to_string())?;
        done.push(("vault secrets", r));
    }
    if let Some(keys) = hooks {
        let r = PgWebhookEndpointsStore::new(pg, keys.clone()).reseal().await;
        let r = r.map_err(|e| format!("webhook secrets: {e}"))?;
        done.push(("webhook secrets", r));
    }
    Ok(done)
}

/// Each row still under another key, then the counts; a failure while any
/// row remains, since its key cannot be dropped yet.
fn report(what: &str, resealed: &Resealed) -> (Vec<String>, ExitCode) {
    let mut lines: Vec<String> = resealed
        .remaining
        .iter()
        .map(|(credential, key)| format!("still under key {key}: {credential}"))
        .collect();
    let (moved, left) = (resealed.moved, resealed.remaining.len());
    lines.push(format!("resealed {moved} {what}; {left} remain under another key"));
    if left > 0 {
        return (lines, ExitCode::FAILURE);
    }
    (lines, ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(vars: &[(&str, &str)]) -> Config {
        let mut all = vec![
            ("DATABASE_URL", "postgres://agentd@127.0.0.1:1/agentd"),
            ("AGENTD_API_BASE_URL", "http://agentd:8080"),
            ("AGENTD_VALKEY_URL", "redis://127.0.0.1:1"),
            ("AGENTD_WORK_TOKEN_KEYS", "k1:000102030405060708090a0b0c0d0e0f"),
            ("AGENTD_API_KEY_PEPPERS", "p1:202122232425262728292a2b2c2d2e2f"),
            ("AGENTD_SECRET_KEYS", "k1:000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"),
        ];
        all.extend_from_slice(vars);
        Config::from_lookup(|k| all.iter().rev().find(|(n, _)| *n == k).map(|(_, v)| (*v).to_owned()))
            .unwrap()
    }

    fn words(cmd: &str) -> Vec<String> {
        vec![cmd.to_owned()]
    }

    #[tokio::test]
    async fn tag_and_reseal_change_nothing_where_the_store_needs_neither_and_say_why() {
        // Nothing listens on the database or Valkey addresses: a command that
        // connected anything would fail.
        let postgres = config(&[]);
        let unkeyed = ("AGENTD_SECRET_KEYS", "");
        let aws = config(&[("AGENTD_SECRETS", "aws_sm"), ("AGENTD_SECRETS_KMS_KEY_ID", "alias/k"), unkeyed]);
        let ssm = config(&[("AGENTD_SECRETS", "aws_ssm"), ("AGENTD_SECRETS_KMS_KEY_ID", "alias/k"), unkeyed]);
        let said = |line: &str| (vec![line.to_owned()], ExitCode::SUCCESS);
        let tag = "nothing to tag: this store records the kind when it writes";
        let reseal = "nothing to reseal: the store's KMS key does the encryption";
        assert_eq!(outcome(&postgres, &words("tag")).await, said(tag));
        assert_eq!(outcome(&ssm, &words("tag")).await, said(tag));
        assert_eq!(outcome(&aws, &words("reseal")).await, said(reseal));
        assert_eq!(outcome(&ssm, &words("reseal")).await, said(reseal));
        let usage = vec![format!("unknown vault-secrets command\n{USAGE}")];
        assert_eq!(outcome(&postgres, &words("rotate")).await, (usage, ExitCode::FAILURE));
    }

    #[tokio::test]
    async fn a_reseal_that_cannot_reach_the_database_fails_and_says_so() {
        let (lines, code) = outcome(&config(&[]), &words("reseal")).await;
        assert_eq!(code, ExitCode::FAILURE);
        assert!(
            lines.len() == 1 && lines[0].starts_with("agentd vault-secrets: secret backend: vault_secrets: "),
            "{lines:?}"
        );
    }

    #[tokio::test]
    async fn a_reseal_seals_webhook_secrets_again_whatever_store_keeps_the_vault_secrets() {
        let aws = config(&[("AGENTD_SECRETS", "aws_sm"), ("AGENTD_SECRETS_KMS_KEY_ID", "alias/k")]);
        let (lines, code) = outcome(&aws, &words("reseal")).await;
        assert_eq!(code, ExitCode::FAILURE);
        assert!(
            lines.len() == 1 && lines[0].starts_with("agentd vault-secrets: webhook secrets: "),
            "{lines:?}"
        );
    }

    #[test]
    fn reseal_names_each_remaining_row_and_fails_while_any_remains() {
        let done = Resealed { moved: 3, remaining: vec![] };
        let lines = vec!["resealed 3 vault secrets; 0 remain under another key".to_owned()];
        assert_eq!(report("vault secrets", &done), (lines, ExitCode::SUCCESS));
        let left = Resealed { moved: 2, remaining: vec![("wrkspc_a/vlt_b/cred_c".into(), "k0".into())] };
        let lines = vec![
            "still under key k0: wrkspc_a/vlt_b/cred_c".to_owned(),
            "resealed 2 vault secrets; 1 remain under another key".to_owned(),
        ];
        assert_eq!(report("vault secrets", &left), (lines, ExitCode::FAILURE));
    }
}
