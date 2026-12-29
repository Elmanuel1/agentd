use super::*;
use shared::{ApiError, Patch};

const SESSION_FIXTURE: &str = include_str!("../../../../../conformance/fixtures/session.create.json");

#[test]
fn fixture_roundtrip_is_lossless() {
    // The July capture predates the agent's `execution_identity` and `budget`.
    let mut original: serde_json::Value = serde_json::from_str(SESSION_FIXTURE).unwrap();
    original["agent"]["execution_identity"] = serde_json::json!({"type": "service_account"});
    original["budget"] = serde_json::Value::Null;
    let s: Session = serde_json::from_str(SESSION_FIXTURE).unwrap();
    assert_eq!(serde_json::to_value(&s).unwrap(), original);
}

#[test]
fn a_provider_knows_a_session_by_its_profile_or_by_its_own_id() {
    // UP-18, UP-19.
    let mut s: Session = serde_json::from_str(SESSION_FIXTURE).unwrap();
    s.metadata.0.insert("user_id".into(), "ada".into());
    assert_eq!(s.end_user(), s.id.as_str());
    s.user_profile_id = Some("uprof_1".into());
    assert_eq!(s.end_user(), "uprof_1");
}

#[test]
fn agent_ref_input_forms() {
    let a: AgentRefInput = serde_json::from_str("\"agent_01XdReZgC7eHpg9b9Nvrwdcm\"").unwrap();
    assert_eq!(a.id(), "agent_01XdReZgC7eHpg9b9Nvrwdcm");
    assert_eq!(a.version(), None);
    let b: AgentRefInput =
        serde_json::from_str(r#"{"type":"agent","id":"agent_01XdReZgC7eHpg9b9Nvrwdcm","version":3}"#)
            .unwrap();
    assert_eq!(b.version(), Some(3));
}

#[test]
fn repo_resource_token_is_never_serialized() {
    let input: SessionResourceInput = serde_json::from_str(
        r#"{"type":"github_repository","url":"https://github.com/o/r","authorization_token":"ghp_secret"}"#,
    )
    .unwrap();
    // The wire type has no token field at all — constructing it drops it.
    let wire = match input {
        SessionResourceInput::GithubRepository { url, mount_path, checkout, .. } => {
            SessionResource::GithubRepository {
                id: None,
                url,
                mount_path,
                checkout,
                created_at: None,
                updated_at: None,
            }
        }
        _ => panic!("wrong variant"),
    };
    let s = serde_json::to_string(&wire).unwrap();
    assert!(!s.contains("ghp_secret"));
    assert!(!s.contains("authorization_token"));
}

#[test]
fn outcome_result_terminality() {
    assert!(OutcomeResult::Satisfied.is_terminal());
    assert!(!OutcomeResult::NeedsRevision.is_terminal());
    assert!(OutcomeResult::MaxIterationsReached.is_terminal());
    assert!(OutcomeResult::Failed.is_terminal());
    assert!(OutcomeResult::Interrupted.is_terminal());
}

fn budgeted(max: u64, spent: Option<u64>) -> Session {
    let mut s: Session = serde_json::from_str(SESSION_FIXTURE).unwrap();
    s.budget = Some(Budget::Limit { max_list_cost: MonetaryAmount::usd(max) });
    s.usage.input_tokens = 100;
    s.usage.list_cost = spent.map(MonetaryAmount::usd);
    s
}

fn reason(e: &ApiError) -> &str {
    e.extra.get("reason").and_then(serde_json::Value::as_str).unwrap_or_default()
}

#[test]
fn a_budget_is_replaced_only_above_the_cost_so_far_and_never_re_added() {
    let limit = |n| Patch::Set(Budget::Limit { max_list_cost: MonetaryAmount::usd(n) });
    let mut s = budgeted(10, Some(12));
    assert_eq!(reason(&s.change_budget(limit(12)).unwrap_err()), "budget_not_raised");
    s.change_budget(limit(100)).unwrap();
    assert_eq!(s.budget, Some(Budget::Limit { max_list_cost: MonetaryAmount::usd(100) }));
    s.change_budget(Patch::Keep).unwrap();
    assert!(s.budget.is_some());
    s.change_budget(Patch::Clear).unwrap();
    assert_eq!(reason(&s.change_budget(limit(500)).unwrap_err()), "budget_create_only");
    let mut unpriced = budgeted(10, None);
    assert_eq!(reason(&unpriced.change_budget(limit(500)).unwrap_err()), "model_not_budgetable");
    let mut fresh = budgeted(10, None);
    fresh.usage.input_tokens = 0;
    fresh.change_budget(limit(1)).unwrap();
    let bad = Patch::Set(Budget::Limit {
        max_list_cost: MonetaryAmount { amount: "5.00".into(), currency: "USD".into() },
    });
    assert_eq!(fresh.change_budget(bad).unwrap_err().status, 400);
    fresh.status = SessionStatus::Terminated;
    assert_eq!(fresh.change_budget(Patch::Clear).unwrap_err().status, 409);
}

fn refusal(
    r: Result<(), ApiError>,
) -> Option<(u16, String, String, serde_json::Map<String, serde_json::Value>)> {
    r.err().map(|e| (e.status, format!("{:?}", e.error_type), e.message, e.extra))
}

#[test]
fn an_archived_or_terminated_session_takes_no_events() {
    let idle: Session = serde_json::from_str(SESSION_FIXTURE).unwrap();
    let archived = Session { archived_at: Some(shared::Timestamp::now()), ..idle.clone() };
    let terminated = Session { status: SessionStatus::Terminated, ..idle.clone() };
    let conflict =
        |message: &str| Some((409, "InvalidRequest".to_owned(), message.to_owned(), serde_json::Map::new()));
    assert_eq!(refusal(idle.writable()), None);
    assert_eq!(refusal(idle.takes_events()), None);
    assert_eq!(
        refusal(terminated.writable()),
        None,
        "a terminated session can still be archived and updated"
    );
    assert_eq!(refusal(archived.writable()), conflict("session is archived and read-only"));
    assert_eq!(refusal(archived.takes_events()), conflict("session is archived and read-only"));
    assert_eq!(refusal(terminated.takes_events()), conflict("cannot send events to a terminated session"));
}

#[test]
fn a_budget_needs_a_list_price_for_every_model_the_agent_runs() {
    test_support::install_prices();
    let mut agent = budgeted(10, None).agent;
    agent.config.model.id = "claude-haiku-4-5".into();
    check_budgetable(&agent).unwrap();
    agent.config.model.id = "openrouter/openai/gpt-6-luna".into();
    check_budgetable(&agent).unwrap();
    let mut roster = agent.clone();
    roster.config.model.id = "claude-unlisted-5".into();
    agent.config.multiagent = Some(agents::types::Multiagent::Coordinator {
        agents: vec![agents::types::RosterMember::Snapshot(Box::new(roster))],
    });
    let e = check_budgetable(&agent).unwrap_err();
    assert_eq!(
        (e.status, e.message.as_str()),
        (400, "budget: no list price is available for model `claude-unlisted-5`")
    );
}

#[test]
fn e145_e146_a_budget_covers_a_roster_s_and_an_advisor_s_bedrock_models() {
    use agents::types::{AdvisorMember, Multiagent, RosterMember};
    test_support::install_prices();
    let mut agent = budgeted(10, None).agent;
    agent.config.model.id = "claude-opus-5-5".into();
    let member = |id: &str| {
        let mut member = agent.clone();
        member.config.model.id = id.into();
        RosterMember::Snapshot(Box::new(member))
    };
    let unlisted = member("bedrock/amazon.unlisted-v1:0");
    let advisor = RosterMember::Advisor(AdvisorMember { model: "bedrock/amazon.nova-pro-v1:0".into() });
    agent.config.multiagent = Some(Multiagent::Coordinator { agents: vec![unlisted] });
    let refused = check_budgetable(&agent).unwrap_err();
    assert!(refused.message.contains("`bedrock/amazon.unlisted-v1:0`"), "{}", refused.message);
    agent.config.multiagent = Some(Multiagent::Coordinator { agents: vec![advisor] });
    check_budgetable(&agent).unwrap();
}
