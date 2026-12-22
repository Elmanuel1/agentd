//! The SDK client: AWS's pooled HTTP client, SigV4 alone, no retries and no
//! deadline of its own.

use aws_common::{RegionalConfig, regional_config};
use aws_sdk_bedrockruntime::Client;
use aws_sdk_bedrockruntime::config::Builder;
use aws_sdk_bedrockruntime::config::retry::RetryConfig;
use aws_smithy_http_client::pool::{self, ConnectionPool};
use aws_smithy_http_client::tls::{Provider, rustls_provider::CryptoMode};

use crate::{BedrockModel, start};

/// Where Bedrock is, and who calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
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

impl BedrockModel {
    /// Build the client `config` describes, and log how it calls Bedrock once
    /// its credentials' source is known. Missing credentials fail the calls,
    /// not this.
    pub async fn connect(config: &BedrockConfig) -> Result<Self, String> {
        let regional = regional_config(&config.region, config.role_arn.as_deref()).await;
        let model = Self::over(config, &regional)?;
        drop(tokio::spawn(start::announce(config.clone(), regional)));
        Ok(model)
    }

    /// The client over `regional`'s credentials.
    pub(crate) fn over(config: &BedrockConfig, regional: &RegionalConfig) -> Result<Self, String> {
        let endpoint = config.endpoint.clone();
        let builder = ConnectionPool::builder();
        // Only a loopback endpoint is plain HTTP; the configuration refuses any other.
        let pool = match endpoint.as_deref().is_some_and(|e| e.starts_with("http://")) {
            true => builder.build_http(),
            false => builder.tls_provider(Provider::rustls(CryptoMode::AwsLc)).build_https(),
        };
        let http = pool::Client::new(&pool.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let mut sdk = Builder::from(&regional.client).http_client(http).retry_config(RetryConfig::disabled());
        sdk.set_endpoint_url(endpoint.clone());
        Ok(Self { client: Client::from_conf(sdk.build()), region: config.region.clone(), endpoint })
    }
}
