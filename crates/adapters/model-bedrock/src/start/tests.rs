use aws_common::regional_config;
use aws_credential_types::provider::error::CredentialsError;
use aws_credential_types::provider::future;

use super::*;

/// Gives credentials found in one part of the chain, fails, or never answers.
#[derive(Debug, Clone)]
enum Chain {
    Gives(Feature),
    Nothing,
    Hangs,
}

impl ProvideCredentials for Chain {
    fn provide_credentials<'a>(&'a self) -> future::ProvideCredentials<'a>
    where
        Self: 'a,
    {
        future::ProvideCredentials::new(async move {
            match self {
                Self::Hangs => std::future::pending().await,
                Self::Nothing => Err(CredentialsError::not_loaded("none")),
                Self::Gives(feature) => {
                    let mut found = Credentials::new("AKID", "secret", Some("token".into()), None, "test");
                    found.get_property_mut_or_default::<Vec<Feature>>().push(feature.clone());
                    Ok(found)
                }
            }
        })
    }
}

/// The start line's source when the chain is `base` and a set role is `role`.
async fn found(base: Chain, role: Option<Chain>) -> Source {
    let config = BedrockConfig {
        region: "us-east-1".into(),
        role_arn: role.as_ref().map(|_| "arn:aws:iam::111122223333:role/r".into()),
        endpoint: None,
        bearer_token_set: false,
    };
    let mut regional = regional_config("us-east-1", None).await;
    let calls_as = role.unwrap_or_else(|| base.clone());
    let calls_as = SharedCredentialsProvider::new(calls_as);
    regional.client = regional.client.into_builder().credentials_provider(calls_as).build();
    regional.base = Some(SharedCredentialsProvider::new(base));
    source(&config, &regional).await
}

fn is(credentials: &'static str, role: &str) -> Source {
    Source { credentials, role: role.into() }
}

#[tokio::test]
async fn b_scenarios_each_part_of_the_default_chain_is_named() {
    for (feature, name) in [
        (Feature::CredentialsEnvVars, "environment"),
        (Feature::CredentialsProfile, "profile"),
        (Feature::CredentialsEnvVarsStsWebIdToken, "web identity"),
        (Feature::CredentialsHttp, "container"),
        (Feature::CredentialsImds, "instance"),
    ] {
        assert_eq!(found(Chain::Gives(feature), None).await, is(name, "none"));
    }
    assert_eq!(found(Chain::Nothing, None).await, is("none", "none"));
}

#[tokio::test(start_paused = true)]
async fn e73_a_lookup_that_hangs_is_given_up_after_five_seconds() {
    let started = tokio::time::Instant::now();
    assert_eq!(found(Chain::Hangs, None).await, is("none", "none"));
    assert_eq!(started.elapsed(), LOOKUP);
}

#[tokio::test]
async fn e20_e117_a_role_is_named_once_assumed_and_unresolved_otherwise() {
    let base = || Chain::Gives(Feature::CredentialsEnvVarsStsWebIdToken);
    let assumed = Chain::Gives(Feature::CredentialsStsAssumeRole);
    assert_eq!(found(base(), Some(assumed)).await, is("web identity", "arn:aws:iam::111122223333:role/r"));
    assert_eq!(found(base(), Some(Chain::Nothing)).await, is("web identity", "unresolved"));
}

#[tokio::test]
async fn e20_the_start_line_says_how_bedrock_is_called_and_as_whom() {
    let role = "arn:aws:iam::111122223333:role/r";
    let config = BedrockConfig {
        region: "us-east-1".into(),
        role_arn: Some(role.into()),
        endpoint: Some("https://user:pass@vpce-1.example/path".into()),
        bearer_token_set: false,
    };
    assert!(!format!("{config:?}").contains("pass"), "BR-58");
    let mut regional = regional_config("us-east-1", None).await;
    let assumed = SharedCredentialsProvider::new(Chain::Gives(Feature::CredentialsStsAssumeRole));
    regional.client = regional.client.into_builder().credentials_provider(assumed).build();
    let base = Chain::Gives(Feature::CredentialsEnvVarsStsWebIdToken);
    regional.base = Some(SharedCredentialsProvider::new(base));
    let (lines, _guard) = test_support::LogLines::capture();
    announce(config, regional).await;
    let said = lines.holding("bedrock: the client is ready");
    let expected = serde_json::json!([{
        "level": "INFO", "message": "bedrock: the client is ready", "region": "us-east-1",
        "endpoint": "vpce-1.example", "auth": "sigv4", "credentials": "web identity", "role": role,
        "tcp_keepalive_s": 30, "sdk_retries": "off", "connect_timeout_s": 3.1, "attempt_timeout": "none",
    }]);
    assert_eq!(serde_json::Value::from(said), expected);
}
