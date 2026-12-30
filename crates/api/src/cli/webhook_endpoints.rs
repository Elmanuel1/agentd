//! `agentd webhook-endpoints …`: the one way to make, list, disable and delete an organization's webhook endpoints
//! and their secrets, through the same services an admin API would call. Every command names the organization,
//! and reaches only its endpoints. A secret's value is printed once, alone on stdout, when it is made; everything
//! else goes to stdout as one line per row, and what happened to stderr.

use std::process::ExitCode;
use std::sync::Arc;

use shared::ports::secrets::ExposeSecret;
use store_postgres::{PgEndpointSecretsStore, PgWebhookEndpointsStore};
use webhooks::{EndpointSecrets, WebhookEndpoints};

use super::command::as_operator;
use crate::backends::postgres::primary;
use crate::config::Config;

/// How to call it.
pub const USAGE: &str = "usage: agentd webhook-endpoints create --org <org_id> --url <https url> [--id <id>]
       agentd webhook-endpoints list --org <org_id>
       agentd webhook-endpoints enable|disable|delete --org <org_id> <endpoint_id>
       agentd webhook-endpoints secrets create|list --org <org_id> <endpoint_id>
       agentd webhook-endpoints secrets delete --org <org_id> <endpoint_id> <secret_id>";

/// One webhook-endpoints command; every one names its organization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookCommand {
    Create { org: String, url: String, id: Option<String> },
    List { org: String },
    Enabled { org: String, endpoint: String, enabled: bool },
    Delete { org: String, endpoint: String },
    CreateSecret { org: String, endpoint: String },
    ListSecrets { org: String, endpoint: String },
    DeleteSecret { org: String, endpoint: String, secret: String },
}

impl WebhookCommand {
    /// The command in `args`, the words after `agentd webhook-endpoints`.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let (mut flags, mut words) = (Vec::new(), Vec::new());
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match arg.strip_prefix("--") {
                Some(name) => {
                    flags.push((name, rest.next().ok_or(format!("--{name} needs a value"))?.clone()))
                }
                None => words.push(arg.as_str()),
            }
        }
        let flag = |name: &str| flags.iter().find(|(n, _)| *n == name).map(|(_, v)| v.clone());
        if let Some((unknown, _)) = flags.iter().find(|(n, _)| !["org", "url", "id"].contains(n)) {
            return Err(format!("unknown flag --{unknown}"));
        }
        let org = flag("org").ok_or("--org is required")?;
        let endpoint = |w: &str| w.to_owned();
        let command = match words.as_slice() {
            ["create"] => Self::Create { org, url: flag("url").ok_or("--url is required")?, id: flag("id") },
            ["list"] => Self::List { org },
            ["enable", e] => Self::Enabled { org, endpoint: endpoint(e), enabled: true },
            ["disable", e] => Self::Enabled { org, endpoint: endpoint(e), enabled: false },
            ["delete", e] => Self::Delete { org, endpoint: endpoint(e) },
            ["secrets", "create", e] => Self::CreateSecret { org, endpoint: endpoint(e) },
            ["secrets", "list", e] => Self::ListSecrets { org, endpoint: endpoint(e) },
            ["secrets", "delete", e, s] => {
                Self::DeleteSecret { org, endpoint: endpoint(e), secret: endpoint(s) }
            }
            _ => return Err("unknown webhook-endpoints command".into()),
        };
        Ok(command)
    }
}

/// Run `args` (the words after `agentd webhook-endpoints`) against `config`'s backends.
#[tracing::instrument(skip_all, name = "api.cli::webhook_endpoints::webhook_endpoints")]
pub async fn webhook_endpoints(config: &Config, args: &[String]) -> ExitCode {
    let command = match WebhookCommand::parse(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let (lines, code) = as_operator(run(config, command))
        .await
        .unwrap_or_else(|e| (vec![format!("agentd webhook-endpoints: {e}")], ExitCode::FAILURE));
    for line in lines {
        eprintln!("{line}");
    }
    code
}

#[tracing::instrument(skip_all, name = "api.cli::webhook_endpoints::run", err(Debug, level = "debug"))]
async fn run(config: &Config, command: WebhookCommand) -> Result<(Vec<String>, ExitCode), String> {
    let keys = config
        .webhooks
        .keys
        .clone()
        .ok_or("AGENTD_SECRET_KEYS is required: endpoint secrets are sealed under it")?;
    let pg = primary(&config.store).await.map_err(|e| e.to_string())?;
    let endpoints = WebhookEndpoints::new(Arc::new(PgWebhookEndpointsStore::new(pg.clone(), keys.clone())));
    let secrets = EndpointSecrets::new(Arc::new(PgEndpointSecretsStore::new(pg, keys)));
    let done = |line: String| Ok((vec![line], ExitCode::SUCCESS));
    let e = |e: webhooks::EndpointError| e.to_string();
    match command {
        WebhookCommand::Create { org, url, id } => {
            let (made, secret) = endpoints.create(&org, &url, id.as_deref()).await.map_err(e)?;
            println!("{}", made.id);
            println!("{}", secret.value.expose_secret());
            done(format!(
                "created webhook endpoint {} of {org} posting to {url}, with secret {} (printed once, above)",
                made.id, secret.id
            ))
        }
        WebhookCommand::List { org } => {
            for row in endpoints.list(&org).await.map_err(e)? {
                let state = if row.enabled { "enabled" } else { "disabled" };
                println!("{} {} {state} {}", row.id, row.url, row.created_at.to_wire());
            }
            Ok((vec![], ExitCode::SUCCESS))
        }
        WebhookCommand::Enabled { org, endpoint, enabled } => {
            endpoints.set_enabled(&org, &endpoint, enabled).await.map_err(e)?;
            let what = if enabled { "enabled" } else { "disabled: new events are not delivered to it" };
            done(format!("webhook endpoint {endpoint} {what}"))
        }
        WebhookCommand::Delete { org, endpoint } => {
            endpoints.delete(&org, &endpoint).await.map_err(e)?;
            done(format!("deleted webhook endpoint {endpoint} with its secrets and deliveries"))
        }
        WebhookCommand::CreateSecret { org, endpoint } => {
            let secret = secrets.create(&org, &endpoint).await.map_err(e)?;
            println!("{}", secret.value.expose_secret());
            done(format!(
                "created secret {} of webhook endpoint {endpoint} (printed once, above); deliveries carry its \
                 signature from now on",
                secret.id
            ))
        }
        WebhookCommand::ListSecrets { org, endpoint } => {
            for row in secrets.list(&org, &endpoint).await.map_err(e)? {
                println!("{} {}", row.id, row.created_at.to_wire());
            }
            Ok((vec![], ExitCode::SUCCESS))
        }
        WebhookCommand::DeleteSecret { org, endpoint, secret } => {
            secrets.delete(&org, &endpoint, &secret).await.map_err(e)?;
            done(format!("deleted secret {secret} of webhook endpoint {endpoint}"))
        }
    }
}

#[cfg(test)]
mod tests;
