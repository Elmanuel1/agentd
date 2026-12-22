//! A replica that runs no loop (`AGENTD_ROLE=api`), started as `main` starts
//! it. Gated by `AGENTD_PG_TESTS=1`, `AGENTD_AWS_ENDPOINT` and
//! `AGENTD_VALKEY_URL`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]

mod common;

use std::collections::HashMap;

use api::Backends;
use api::config::{Config, ConfigError};
use test_support::LogLines;

fn api_replica(vars: &[(&str, String)]) -> Result<Config, ConfigError> {
    let mut all = HashMap::from([
        ("AGENTD_ROLE", "api".to_owned()),
        ("DATABASE_URL", "postgres://agentd:agentd@localhost:5432/agentd".to_owned()),
        ("AGENTD_SECRET_KEYS", format!("k1:{}", "01".repeat(32))),
        ("AGENTD_API_BASE_URL", "http://agentd.test".to_owned()),
        ("AGENTD_VALKEY_URL", "redis://localhost:6379".to_owned()),
        ("AGENTD_WORK_TOKEN_KEYS", "k1:000102030405060708090a0b0c0d0e0f".to_owned()),
        ("AGENTD_API_KEY_PEPPERS", "p1:202122232425262728292a2b2c2d2e2f".to_owned()),
        ("AWS_BEARER_TOKEN_BEDROCK", "b".to_owned()),
    ]);
    all.extend(vars.iter().cloned());
    Config::from_lookup(|k| all.get(k).cloned())
}

#[test]
fn br_95_a_replica_with_no_loop_still_checks_the_bedrock_settings() {
    let refused = api_replica(&[("AGENTD_BEDROCK_REGION", "us".into())]).unwrap_err();
    assert_eq!(refused.var, "AGENTD_BEDROCK_REGION");
}

/// A client logs that it ignores the bearer token as its first act, before it
/// looks up any credentials.
#[tokio::test]
async fn e147_a_replica_with_no_loop_builds_no_bedrock_client() {
    let (Ok(valkey), true) = (std::env::var("AGENTD_VALKEY_URL"), common::enabled()) else { return };
    let stamp = common::stamp();
    let mut vars = vec![
        ("AGENTD_BEDROCK_REGION", "us-east-1".to_owned()),
        ("AGENTD_VALKEY_URL", valkey),
        ("AGENTD_AWS_ENDPOINT", std::env::var("AGENTD_AWS_ENDPOINT").unwrap()),
        ("AGENTD_BLOB_BUCKET", format!("agentdreplica{stamp}")),
        ("AGENTD_S3_CREATE_BUCKET", "true".to_owned()),
        ("AGENTD_CHANGES_PREFIX", format!("replica{stamp}")),
    ];
    vars.extend(std::env::var("DATABASE_URL").ok().map(|url| ("DATABASE_URL", url)));
    let config = api_replica(&vars).unwrap();
    assert!(config.bedrock.is_some());
    let (lines, _guard) = LogLines::capture();
    let started = Backends::from_config(&config).await;
    tokio::task::yield_now().await;
    assert!(started.is_ok(), "{:?}", started.err());
    assert_eq!(lines.holding("bedrock:"), Vec::<serde_json::Value>::new());
}
