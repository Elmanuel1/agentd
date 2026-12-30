//! The start line: how this replica calls Bedrock, and as whom.

use std::time::Duration;

use aws_common::{RegionalConfig, authority, role_refusal};
use aws_credential_types::Credentials;
use aws_credential_types::credential_feature::AwsCredentialFeature as Feature;
use aws_credential_types::provider::{ProvideCredentials, SharedCredentialsProvider};
use tokio::time::timeout_at;

use crate::BedrockConfig;
use crate::connect::TCP_KEEPALIVE;

/// How long finding the credentials' source may take.
const LOOKUP: Duration = Duration::from_secs(5);

/// Where credentials came from, and whether the role was assumed.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub(crate) credentials: &'static str,
    pub(crate) role: String,
}

#[tracing::instrument(skip_all, name = "model.bedrock.start::announce")]
pub(crate) async fn announce(config: BedrockConfig, regional: RegionalConfig) {
    if config.bearer_token_set {
        tracing::warn!("bedrock: AWS_BEARER_TOKEN_BEDROCK is ignored; requests are signed with SigV4");
    }
    let source = source(&config, &regional).await;
    let host = config.endpoint.as_deref().map(authority);
    tracing::info!(
        region = %config.region, endpoint = host.unwrap_or("regional"), auth = "sigv4",
        credentials = source.credentials, role = %source.role,
        tcp_keepalive_s = TCP_KEEPALIVE.as_secs(), sdk_retries = "off",
        connect_timeout_s = 3.1, attempt_timeout = "none", "bedrock: the client is ready"
    );
}

#[tracing::instrument(skip_all, name = "model.bedrock.start::source")]
pub(crate) async fn source(config: &BedrockConfig, regional: &RegionalConfig) -> Source {
    let deadline = tokio::time::Instant::now() + LOOKUP;
    let look_up = async |provider: &SharedCredentialsProvider| {
        timeout_at(deadline, provider.provide_credentials()).await.ok()
    };
    let base = match &regional.base {
        Some(base) => look_up(base).await.and_then(Result::ok),
        None => None,
    };
    let credentials = base.as_ref().map_or("none", kind);
    let (Some(arn), Some(role)) = (&config.role_arn, regional.client.credentials_provider()) else {
        return Source { credentials, role: "none".into() };
    };
    match look_up(&role).await {
        Some(Ok(_)) => Source { credentials, role: arn.clone() },
        Some(Err(e)) if role_refusal(&e).is_some() => {
            Source { credentials: "assume_role_failed", role: arn.clone() }
        }
        _ => Source { credentials, role: "unresolved".into() },
    }
}

/// The part of the default chain that gave `credentials`.
fn kind(credentials: &Credentials) -> &'static str {
    let features = credentials.get_property::<Vec<Feature>>().map(Vec::as_slice).unwrap_or_default();
    let from = |wanted: &[Feature]| features.iter().any(|f| wanted.contains(f));
    if from(&[
        Feature::CredentialsEnvVarsStsWebIdToken,
        Feature::CredentialsProfileStsWebIdToken,
        Feature::CredentialsStsAssumeRoleWebId,
    ]) {
        return "web identity";
    }
    if from(&[Feature::CredentialsEnvVars]) {
        return "environment";
    }
    if from(&[Feature::CredentialsHttp]) {
        return "container";
    }
    if from(&[Feature::CredentialsImds]) {
        return "instance";
    }
    "profile"
}

#[cfg(test)]
mod tests;
