//! Amazon Bedrock: `AGENTD_BEDROCK_REGION` turns it on.

use model_bedrock::BedrockConfig;

use super::{ConfigError, endpoint};

const REGION: &str = "AGENTD_BEDROCK_REGION";
const ENDPOINT: &str = "AGENTD_BEDROCK_ENDPOINT";

/// The Bedrock settings; `None`, with none of the others read, when no region is set.
pub(super) fn from_lookup(
    get: &impl Fn(&str) -> Option<String>,
) -> Result<Option<BedrockConfig>, ConfigError> {
    let set = |var: &str| get(var).filter(|v| !v.is_empty());
    let Some(region) = set(REGION) else { return Ok(None) };
    if !is_region(&region) {
        let reason = format!("`{region}` is not an AWS region, such as `us-east-1`");
        return Err(ConfigError { var: REGION, reason });
    }
    let endpoint = endpoint(&set, ENDPOINT)?;
    if let Some(e) = endpoint.as_deref().filter(|e| !is_private(e)) {
        let e = aws_common::authority(e);
        let reason = format!("`{e}` is plain http to a host that is not loopback; use https://");
        return Err(ConfigError { var: ENDPOINT, reason });
    }
    Ok(Some(BedrockConfig {
        region,
        role_arn: set("AGENTD_BEDROCK_ROLE_ARN"),
        endpoint,
        bearer_token_set: set("AWS_BEARER_TOKEN_BEDROCK").is_some(),
    }))
}

/// `us-east-1`, `us-gov-west-1`: two letters, one or more words, a number.
fn is_region(region: &str) -> bool {
    let parts: Vec<&str> = region.split('-').collect();
    let [country, words @ .., number] = parts.as_slice() else { return false };
    let letters = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_lowercase());
    country.len() == 2
        && letters(country)
        && !words.is_empty()
        && words.iter().all(|word| letters(word))
        && !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
}

/// `endpoint` is TLS, or stays on this machine: prompts, signatures and
/// session tokens go to it.
fn is_private(endpoint: &str) -> bool {
    let Ok(url) = url::Url::parse(endpoint) else { return false };
    let local = match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost" || name.ends_with(".localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    url.scheme() == "https" || local
}
