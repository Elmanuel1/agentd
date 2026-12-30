//! The Bedrock settings.

use super::*;

const SCENARIOS: &str = include_str!("../../../../../.specs/bedrock-provider/test-scenarios.md");

/// Every row of table B that a setting decides: whether agentd starts, with
/// or without Bedrock, and the variable a refusal names. Who the credentials
/// come from is the client's (`model-bedrock`).
#[test]
fn b_scenarios() {
    let mut rows = 0;
    let row = |l: &&str| l.strip_prefix("| B").is_some_and(|rest| rest.starts_with(char::is_numeric));
    for line in SCENARIOS.lines().filter(row) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let [scenario, region, _, role, endpoint, bearer, expected, _] = cells.as_slice() else {
            panic!("{line}")
        };
        let mut vars = Vec::new();
        if *region == "set" {
            vars.push(("AGENTD_BEDROCK_REGION", "us-east-1"));
        }
        if *role == "set" {
            vars.push(("AGENTD_BEDROCK_ROLE_ARN", "arn:aws:iam::111122223333:role/r"));
        }
        if *bearer == "set" {
            vars.push(("AWS_BEARER_TOKEN_BEDROCK", "b"));
        }
        match *endpoint {
            "unset" => {}
            "https VPC endpoint" => vars.push(("AGENTD_BEDROCK_ENDPOINT", "https://vpce-1.example")),
            url => vars.push(("AGENTD_BEDROCK_ENDPOINT", url)),
        }
        let started = config(&vars);
        rows += 1;
        if expected.starts_with("start refused") {
            assert_eq!(started.unwrap_err().var, "AGENTD_BEDROCK_ENDPOINT", "{scenario}");
            continue;
        }
        let bedrock = started.unwrap().bedrock;
        assert_eq!(bedrock.is_some(), *region == "set", "{scenario}: {expected}");
        let Some(bedrock) = bedrock else { continue };
        assert_eq!(bedrock.role_arn.is_some(), *role == "set", "{scenario}");
        assert_eq!(bedrock.endpoint.is_some(), *endpoint != "unset", "{scenario}");
        assert_eq!(bedrock.bearer_token_set, *bearer == "set", "{scenario}");
    }
    assert_eq!(rows, 192);
}

#[test]
fn e75_an_empty_setting_is_an_unset_one() {
    let bedrock = |vars: &[(&str, &str)]| config(vars).unwrap().bedrock;
    assert_eq!(bedrock(&[("AGENTD_BEDROCK_REGION", "")]), None);
    assert_eq!(bedrock(&[("AGENTD_BEDROCK_ROLE_ARN", "")]), None);
    let set = bedrock(&[
        ("AGENTD_BEDROCK_REGION", "us-east-1"),
        ("AGENTD_BEDROCK_ROLE_ARN", ""),
        ("AGENTD_BEDROCK_ENDPOINT", ""),
    ])
    .unwrap();
    assert_eq!((set.role_arn, set.endpoint), (None, None));
}

#[test]
fn e121_a_region_that_is_not_one_refuses_to_start() {
    for bad in ["us-east1", "us", "us-east-", "US-EAST-1", "us--1", "us-east-1a", "https://x"] {
        let error = config(&[("AGENTD_BEDROCK_REGION", bad)]).unwrap_err();
        assert_eq!(error.var, "AGENTD_BEDROCK_REGION", "{bad}");
    }
    for good in ["us-east-1", "us-gov-west-1", "ap-southeast-2"] {
        config(&[("AGENTD_BEDROCK_REGION", good)]).unwrap();
    }
}

#[test]
fn a_refused_endpoint_is_named_by_its_host_alone() {
    for bad in ["http://user:pass@localstack:4566/x", "http://user:pass@bedrock.example.com/x"] {
        let vars = [("AGENTD_BEDROCK_REGION", "us-east-1"), ("AGENTD_BEDROCK_ENDPOINT", bad)];
        let reason = config(&vars).unwrap_err().reason;
        assert!(!reason.contains("pass") && !reason.contains("/x"), "{reason}");
    }
}
