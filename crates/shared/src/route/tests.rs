use std::collections::HashSet;
use std::sync::Arc;

use serde_json::Value;

use super::*;
use crate::limits::ModelCatalog;
use crate::prices::Feed;

const PINNED: &str = include_str!("../../../../conformance/fixtures/model-prices.json");
const SCENARIOS: &str = include_str!("../../../../.specs/bedrock-provider/test-scenarios.md");
const OPENROUTER: &str = "openai/gpt-6-luna";

fn read(region: Option<&str>) -> Lists {
    let list: Value = serde_json::from_str(PINNED).unwrap();
    Lists {
        models: Some(Arc::new(Feed::parse(&list, region))),
        openrouter: Some(Arc::new(HashSet::from([OPENROUTER.to_owned()]))),
    }
}

/// Lists read, and holding none of the scenarios' models.
fn without() -> Lists {
    Lists { models: Some(Arc::new(Feed::default())), openrouter: Some(Arc::default()) }
}

fn accepted(lists: &Lists, ids: &[&str]) {
    let catalog = ModelCatalog::of(lists.clone());
    for id in ids {
        assert!(catalog.supports(id), "{id} is refused");
    }
}

fn refused(lists: &Lists, ids: &[&str]) {
    let catalog = ModelCatalog::of(lists.clone());
    for id in ids {
        assert!(!catalog.supports(id), "{id} is accepted");
    }
}

/// Every row of table A: the id's route, and whether it is accepted and
/// budgetable, by the state of its list.
#[test]
fn a_scenarios() {
    let mut rows = 0;
    let row = |l: &&str| l.strip_prefix("| A").is_some_and(|rest| rest.starts_with(char::is_numeric));
    for line in SCENARIOS.lines().filter(row) {
        let cells: Vec<&str> = line.trim_matches('|').split('|').map(str::trim).collect();
        let [scenario, id, _, list, session, expected, _] = cells.as_slice() else { panic!("{line}") };
        let id = id.trim_matches('`');
        let lists = match *list {
            "first read failed" => Lists::default(),
            "has the id" => read(None),
            "lacks the id" => without(),
            other => panic!("{scenario}: {other}"),
        };
        let route = route(id).unwrap();
        assert_eq!(
            route.accepts(id, &lists),
            !expected.starts_with("agent refused"),
            "{scenario}: {expected}"
        );
        if *session == "budgeted" && route.accepts(id, &lists) {
            let budgetable = route.reports_cost() || route.price(id, 0, &lists).is_some();
            assert_eq!(budgetable, !expected.contains("refused as unpriced"), "{scenario}: {expected}");
        }
        if expected.contains("InvokeModel") {
            assert_eq!(route.api(id), "invoke", "{scenario}");
        }
        if expected.contains("Converse") {
            assert_eq!(route.api(id), "converse", "{scenario}");
        }
        rows += 1;
    }
    assert_eq!(rows, 48);
}

#[test]
fn an_id_goes_to_the_provider_its_prefix_names_without_the_prefix() {
    let sent = |id: &'static str| route(id).map(|r| (r.name(), r.sent(id)));
    assert_eq!(sent("claude-opus-5-5"), Some(("anthropic", "claude-opus-5-5")));
    assert_eq!(sent("openrouter/openai/gpt-6-luna"), Some(("openrouter", "openai/gpt-6-luna")));
    assert_eq!(sent("bedrock/amazon.nova-pro-v1:0"), Some(("bedrock", "amazon.nova-pro-v1:0")));
    assert_eq!(sent("openai/gpt-6-luna"), None, "E1");
    assert_eq!(sent("foo/bar"), None, "E2");
}

#[test]
fn e52_e55_a_bedrock_id_needs_a_chat_entry_with_a_window() {
    refused(
        &read(None),
        &[
            "bedrock/bedrock_mantle/openai.gpt-oss-120b",
            "bedrock/openai.gpt-oss-120b",
            "bedrock/twelvelabs.pegasus-1-2-v1:0",
            "bedrock/amazon.titan-embed-text-v2:0",
            "bedrock/",
        ],
    );
}

#[test]
fn e93_e94_e95_e134_only_claude_4_5_and_later_is_served() {
    let lists = read(None);
    refused(
        &lists,
        &[
            "claude-3-5-haiku-20241022",
            "bedrock/anthropic.claude-3-haiku-20240307-v1:0",
            "bedrock/us.anthropic.claude-opus-4-20250514-v1:0",
            "bedrock/global.anthropic.claude-sonnet-4-20250514-v1:0",
            "bedrock/anthropic.claude-opus-4-1-20250805-v1:0",
            "bedrock/anthropic.claude-v2:1",
            "bedrock/anthropic.claude-haiku-4-5@20251001",
            "claude-mythos-preview",
        ],
    );
    accepted(&lists, &["bedrock/global.anthropic.claude-haiku-5-5", "claude-sonnet-4-5-20250929"]);
}

#[test]
fn e96_e97_e129_before_a_read_the_name_rules_still_hold() {
    let unread = Lists::default();
    refused(
        &unread,
        &[
            "claude-3-5-haiku-20241022",
            "bedrock/anthropic.claude-3-5-haiku-20241022-v1:0",
            "gpt-4",
            "bedrock/claude-sonnet-4-5-20250929-v1:0",
            "bedrock/invoke/anthropic.claude-3-5-sonnet-20240620-v1:0",
        ],
    );
    accepted(&unread, &["claude-haiku-4-5", "bedrock/amazon.nova-pro-v1:0"]);
}

#[test]
fn e107_e108_e109_a_deployment_s_regional_ids_are_accepted() {
    accepted(&read(Some("us-east-1")), &["bedrock/moonshotai.kimi-k2-thinking"]);
    accepted(&read(Some("eu-west-1")), &["bedrock/moonshotai.kimi-k2-thinking"]);
}

#[test]
fn e110_e111_a_claude_id_with_no_vendor_and_an_id_with_a_slash_are_refused() {
    refused(
        &read(None),
        &[
            "bedrock/claude-sonnet-4-5-20250929-v1:0",
            "bedrock/us.claude-sonnet-4-5-20250929-v1:0",
            "bedrock/invoke/anthropic.claude-3-5-sonnet-20240620-v1:0",
            "bedrock/mantle/anthropic.claude-opus-5-5",
            "bedrock/claude_platform/claude-opus-5-5",
            "bedrock/us-east-1/deepseek.v3.2",
        ],
    );
}

#[test]
fn e57_an_openrouter_id_is_checked_against_its_own_list() {
    let lists = Lists { models: None, openrouter: Some(Arc::default()) };
    refused(&lists, &["openrouter/openai/gpt-6-luna"]);
    accepted(&lists, &["claude-opus-5-5"]);
}

#[test]
fn e18_e44_a_bedrock_anthropic_model_compacts_as_its_anthropic_name_does() {
    let lists = read(None);
    let mode = |id: &str| route(id).unwrap().compaction(id, &lists);
    for id in ["jp.anthropic.claude-opus-5-5", "us-gov.anthropic.claude-opus-5-5"] {
        assert_eq!(anthropic_name(id), Some("claude-opus-5-5"));
        assert_eq!(mode(&format!("bedrock/{id}")), CompactionMode::Provider);
    }
    let haiku = "us.anthropic.claude-haiku-4-5-20251001-v1:0";
    assert_eq!(anthropic_name(haiku), Some("claude-haiku-4-5-20251001"));
    assert_eq!(mode(&format!("bedrock/{haiku}")), CompactionMode::Handoff);
    assert_eq!(mode("bedrock/amazon.nova-pro-v1:0"), CompactionMode::Handoff);
    assert_eq!(mode("openrouter/openai/gpt-6-luna"), CompactionMode::Handoff);
    assert_eq!(anthropic_name("amazon.nova-pro-v1:0"), None);
}

#[test]
fn e58_before_a_read_an_anthropic_api_model_compacts_with_the_provider() {
    let mode = |id: &str| route(id).unwrap().compaction(id, &Lists::default());
    assert_eq!(mode("claude-haiku-4-5"), CompactionMode::Provider);
    assert_eq!(mode("bedrock/global.anthropic.claude-opus-5-5"), CompactionMode::Handoff);
}

#[test]
fn e76_a_dated_id_prices_at_its_own_entry() {
    let lists = read(None);
    let id = "claude-haiku-4-5-20251001";
    accepted(&lists, &[id]);
    assert_eq!(route(id).unwrap().price(id, 0, &lists).unwrap().input, 1_000);
    let pegasus = "bedrock/twelvelabs.pegasus-1-2-v1:0";
    assert_eq!(route(pegasus).unwrap().price(pegasus, 0, &lists), None, "E118");
}
