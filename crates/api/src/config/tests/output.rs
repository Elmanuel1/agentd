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
