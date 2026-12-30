//! AWS configuration bound to one region and to AWS's own endpoints, for a
//! client whose requests must go nowhere the operator did not name to agentd.

use std::error::Error;

use aws_config::{BehaviorVersion, Region, SdkConfig};
use aws_credential_types::provider::SharedCredentialsProvider;
use aws_sdk_sts::error::ProvideErrorMetadata;
use aws_sdk_sts::operation::assume_role::AssumeRoleError;
use aws_types::service_config::{LoadServiceConfig, ServiceConfigKey};

/// The configuration of a client in one region.
#[derive(Debug, Clone)]
pub struct RegionalConfig {
    /// What the client is built from: calls as the assumed role when one is set.
    pub client: SdkConfig,
    /// The default chain's credentials, before any role.
    pub base: Option<SharedCredentialsProvider>,
}

/// Leaves out every per-service setting of the environment and the profile:
/// `AWS_ENDPOINT_URL_<SERVICE>` and `AWS_BEARER_TOKEN_<SERVICE>` among them.
#[derive(Debug)]
struct NoServiceConfig;

impl LoadServiceConfig for NoServiceConfig {
    fn load_config(&self, _: ServiceConfigKey<'_>) -> Option<String> {
        None
    }
}

/// The default chain's configuration in `region`, whatever region or endpoint
/// the environment or the profile names, calling as `role_arn` when given.
#[tracing::instrument(skip_all, name = "aws.common.regional::regional_config")]
pub async fn regional_config(region: &str, role_arn: Option<&str>) -> RegionalConfig {
    let region = Region::new(region.to_owned());
    let loaded = aws_config::defaults(BehaviorVersion::latest()).region(region).load().await;
    over(loaded, role_arn).await
}

#[tracing::instrument(skip_all, name = "aws.common.regional::over")]
async fn over(loaded: SdkConfig, role_arn: Option<&str>) -> RegionalConfig {
    let shared = without_inherited(loaded);
    let base = shared.credentials_provider();
    RegionalConfig { client: crate::as_role(shared, role_arn).await, base }
}

/// `loaded` with AWS's own endpoints for the clients built from it, the role's
/// STS included, and no bearer token of a signed-in profile.
fn without_inherited(loaded: SdkConfig) -> SdkConfig {
    let mut builder = loaded.into_builder().service_config(NoServiceConfig);
    builder.set_endpoint_url(None);
    builder.set_token_provider(None);
    builder.build()
}

/// STS's refusal to assume a role, which someone must fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleRefusal {
    /// STS's error code.
    pub code: String,
    /// STS's message.
    pub message: String,
}

const REFUSALS: [&str; 5] = [
    "AccessDenied",
    "RegionDisabledException",
    "InvalidClientTokenId",
    "ExpiredTokenException",
    "MalformedPolicyDocument",
];

/// The refusal of the role behind `error`, when that is why it failed.
#[must_use]
pub fn role_refusal(error: &(dyn Error + 'static)) -> Option<RoleRefusal> {
    let mut causes = std::iter::successors(Some(error), |&e| e.source());
    let refused = causes.find_map(|e| e.downcast_ref::<AssumeRoleError>())?;
    let code = refused.code().filter(|code| REFUSALS.contains(code))?;
    Some(RoleRefusal { code: code.to_owned(), message: refused.message().unwrap_or_default().to_owned() })
}

#[cfg(test)]
mod role_tests;

#[cfg(test)]
mod tests {
    use aws_credential_types::Token;
    use aws_credential_types::provider::error::CredentialsError;
    use aws_credential_types::provider::token::SharedTokenProvider;
    use aws_sdk_sts::error::ErrorMetadata;

    use super::*;

    fn refused(code: &str) -> CredentialsError {
        let meta = ErrorMetadata::builder().code(code).message("not allowed").build();
        CredentialsError::provider_error(AssumeRoleError::generic(meta))
    }

    #[test]
    fn e133_only_a_refusal_someone_must_fix_is_a_role_refusal() {
        let refusal = role_refusal(&refused("AccessDenied")).unwrap();
        assert_eq!((refusal.code.as_str(), refusal.message.as_str()), ("AccessDenied", "not allowed"));
        assert_eq!(role_refusal(&refused("ServiceUnavailable")), None, "E117");
        assert_eq!(role_refusal(&CredentialsError::not_loaded("none")), None, "E116");
    }

    #[test]
    fn e101_e102_an_endpoint_or_token_the_environment_names_reaches_no_client() {
        #[derive(Debug)]
        struct Localstack;
        impl LoadServiceConfig for Localstack {
            fn load_config(&self, _: ServiceConfigKey<'_>) -> Option<String> {
                Some("http://localstack:4566".into())
            }
        }
        let loaded = SdkConfig::builder().endpoint_url("http://localstack:4566").service_config(Localstack);
        let loaded = loaded.token_provider(SharedTokenProvider::new(Token::new("bearer", None)));
        let config = without_inherited(loaded.build());
        assert_eq!(config.endpoint_url(), None);
        assert!(config.token_provider().is_none());
        let key = ServiceConfigKey::builder()
            .service_id("Bedrock Runtime")
            .env("AWS_ENDPOINT_URL")
            .profile("endpoint_url")
            .build()
            .unwrap();
        assert_eq!(config.service_config().unwrap().load_config(key), None);
    }

    #[tokio::test]
    async fn e68_the_region_named_is_the_one_used_and_no_endpoint_is_inherited() {
        let config = regional_config("eu-west-2", None).await;
        assert_eq!(config.client.region().map(Region::as_ref), Some("eu-west-2"));
        assert_eq!(config.client.endpoint_url(), None);
    }
}
