//! The role the client calls as, assumed at a stand-in STS.

use aws_config::sts::AssumeRoleProvider;
use aws_credential_types::provider::error::CredentialsError;
use aws_credential_types::provider::{ProvideCredentials, future};

use super::*;

const ROLE: &str = "arn:aws:iam::111122223333:role/r";
const REFUSED: &str = r#"<ErrorResponse xmlns="https://sts.amazonaws.com/doc/2011-06-15/"><Error><Type>Sender</Type>
    <Code>AccessDenied</Code><Message>not allowed</Message></Error><RequestId>r</RequestId></ErrorResponse>"#;

#[derive(Debug)]
struct NoCredentials;

impl ProvideCredentials for NoCredentials {
    fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
    where
        Self: 'a,
    {
        future::ProvideCredentials::ready(Err(CredentialsError::not_loaded("none")))
    }
}

/// A configuration that calls `bedrock` as [`ROLE`], assumed at `sts` with `base`.
async fn as_role(
    bedrock: &Bedrock,
    sts: &Bedrock,
    base: SharedCredentialsProvider,
) -> (BedrockConfig, RegionalConfig) {
    let config = BedrockConfig { role_arn: Some(ROLE.into()), ..bedrock.config() };
    let client = regional_config(&config.region, None).await.client;
    let to_sts = client.clone().into_builder().endpoint_url(&sts.endpoint).credentials_provider(base.clone());
    let role = AssumeRoleProvider::builder(ROLE).session_name("agentd").configure(&to_sts.build());
    let role = SharedCredentialsProvider::new(role.build().await);
    let client = client.into_builder().credentials_provider(role).build();
    (config, RegionalConfig { client, base: Some(base) })
}

#[tokio::test]
async fn e133_a_role_sts_refuses_is_an_error_line_and_a_retryable_failure() {
    let (bedrock, sts) = (
        Bedrock::answering(vec![ok(NOVA)]).await,
        Bedrock::answering(vec![response(403, "", REFUSED)]).await,
    );
    let base = SharedCredentialsProvider::new(Credentials::new("AKID", SECRETS[0], None, None, "test"));
    let (config, regional) = as_role(&bedrock, &sts, base).await;
    let model = BedrockModel::over(&config, &regional).unwrap();
    let (lines, _guard) = LogLines::capture();
    let error = complete(&model, request(NOVA)).await.unwrap_err();
    assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Retryable, "assume_role_failed"));
    let logged = failures(&lines);
    assert_eq!(logged.len(), 1, "{logged:?}");
    let fields = ["level", "code", "error"].map(|f| logged[0][f].as_str().unwrap());
    assert_eq!(fields, ["ERROR", "assume_role_failed", "AccessDenied: not allowed"]);
    assert!(sts.asked()[0].contains("Action=AssumeRole") && bedrock.asked().is_empty());
    let source = crate::start::source(&config, &regional).await;
    assert_eq!((source.credentials, source.role.as_str()), ("assume_role_failed", ROLE));
}

#[tokio::test]
async fn e116_a_role_with_no_credentials_to_assume_it_is_a_warning() {
    let (bedrock, sts) = (Bedrock::answering(Vec::new()).await, Bedrock::answering(Vec::new()).await);
    let (config, regional) = as_role(&bedrock, &sts, SharedCredentialsProvider::new(NoCredentials)).await;
    let model = BedrockModel::over(&config, &regional).unwrap();
    let (lines, _guard) = LogLines::capture();
    let error = complete(&model, request(NOVA)).await.unwrap_err();
    assert_eq!((error.class, error.kind.as_str()), (ErrorClass::Retryable, "DispatchFailure"));
    let logged = failures(&lines);
    assert_eq!((logged.len(), logged[0]["level"].as_str()), (1, Some("WARN")));
    assert!(sts.asked().is_empty() && bedrock.asked().is_empty());
}
