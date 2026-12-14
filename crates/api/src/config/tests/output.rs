//! The output cap per model call, and the continuations of a cut-off reply.

use super::config;

#[test]
fn the_output_cap_is_left_to_the_model_unless_set_and_continuations_default_to_eight() {
    let c = config(&[]).unwrap().agent_loop;
    assert_eq!((c.max_output_tokens, c.max_continuations), (None, 8));
    let set = [("AGENTD_MAX_OUTPUT_TOKENS", "64000"), ("AGENTD_MAX_CONTINUATIONS", "3")];
    let c = config(&set).unwrap().agent_loop;
    assert_eq!((c.max_output_tokens, c.max_continuations), (Some(64_000), 3));
    for var in ["AGENTD_MAX_OUTPUT_TOKENS", "AGENTD_MAX_CONTINUATIONS"] {
        assert_eq!(config(&[(var, "0")]).unwrap_err().var, var);
    }
}

#[test]
fn a_claim_is_leased_for_thirty_seconds_unless_set() {
    let lease = |set: &[(&str, &str)]| config(set).unwrap().agent_loop.lease;
    assert_eq!(lease(&[]), std::time::Duration::from_secs(30));
    assert_eq!(lease(&[("AGENTD_LOOP_LEASE_SECONDS", "45")]), std::time::Duration::from_secs(45));
    assert_eq!(config(&[("AGENTD_LOOP_LEASE_SECONDS", "0")]).unwrap_err().var, "AGENTD_LOOP_LEASE_SECONDS");
}
