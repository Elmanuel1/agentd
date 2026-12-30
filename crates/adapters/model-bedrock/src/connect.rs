//! The SDK client: AWS's pooled HTTP client, SigV4 alone, no retries and no
//! deadline of its own.

use std::time::Duration;

use aws_common::{RegionalConfig, authority, regional_config};
use aws_sdk_bedrockruntime::Client;
use aws_sdk_bedrockruntime::config::Builder;
use aws_sdk_bedrockruntime::config::retry::RetryConfig;
use aws_smithy_http_client::pool::{self, ConnectionPool};
use aws_smithy_http_client::tls::{Provider, rustls_provider::CryptoMode};
use aws_smithy_runtime_api::client::auth::AuthSchemeId;

use crate::{BedrockModel, start};

/// How often an idle connection is probed.
pub(crate) const TCP_KEEPALIVE: Duration = Duration::from_secs(30);

/// Where Bedrock is, and who calls it.
#[derive(Clone, PartialEq, Eq)]
pub struct BedrockConfig {
    /// `AGENTD_BEDROCK_REGION`.
    pub region: String,
    /// `AGENTD_BEDROCK_ROLE_ARN`: the role to call as.
    pub role_arn: Option<String>,
    /// `AGENTD_BEDROCK_ENDPOINT`: a VPC endpoint or gateway to call instead
    /// of the region's own endpoint.
    pub endpoint: Option<String>,
    /// `AWS_BEARER_TOKEN_BEDROCK` is set, which agentd does not use.
    pub bearer_token_set: bool,
}

impl std::fmt::Debug for BedrockConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BedrockConfig")
            .field("region", &self.region)
            .field("role_arn", &self.role_arn)
            .field("endpoint", &self.endpoint.as_deref().map(authority))
            .field("bearer_token_set", &self.bearer_token_set)
            .finish()
    }
}

impl BedrockModel {
    /// Build the client `config` describes, and log how it calls Bedrock once
    /// its credentials' source is known. Missing credentials fail the calls,
    /// not this.
    #[tracing::instrument(skip_all, name = "model.bedrock.connect::connect", err(Debug, level = "debug"))]
    pub async fn connect(config: &BedrockConfig) -> Result<Self, String> {
        let regional = regional_config(&config.region, config.role_arn.as_deref()).await;
        let model = Self::over(config, &regional)?;
        drop(shared::task::detach(start::announce(config.clone(), regional)));
        Ok(model)
    }

    /// The client over `regional`'s credentials.
    pub(crate) fn over(config: &BedrockConfig, regional: &RegionalConfig) -> Result<Self, String> {
        let endpoint = config.endpoint.clone();
        let builder = ConnectionPool::builder().tcp_keepalive(TCP_KEEPALIVE);
        // Only a loopback endpoint is plain HTTP; the configuration refuses any other.
        let pool = match endpoint.as_deref().is_some_and(|e| e.starts_with("http://")) {
            true => builder.build_http(),
            false => builder.tls_provider(Provider::rustls(CryptoMode::AwsLc)).build_https(),
        };
        let http = pool::Client::new(&pool.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let mut sdk = Builder::from(&regional.client).http_client(http).retry_config(RetryConfig::disabled());
        // `AWS_AUTH_SCHEME_PREFERENCE` must not put another scheme before SigV4.
        sdk = sdk.auth_scheme_preference([AuthSchemeId::new("sigv4")]);
        sdk.set_endpoint_url(endpoint.clone());
        Ok(Self { client: Client::from_conf(sdk.build()), region: config.region.clone(), endpoint })
    }
}
