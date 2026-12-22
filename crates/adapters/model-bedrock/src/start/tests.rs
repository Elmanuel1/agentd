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

#[test]
fn an_endpoint_is_logged_as_its_host_alone() {
    assert_eq!(host("https://user:pass@vpce-1.example:443/path?q=1"), "vpce-1.example:443");
    assert_eq!(host("http://[::1]:4566"), "[::1]:4566");
}
