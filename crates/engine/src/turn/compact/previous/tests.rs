use crate::model::{PreviousCall, StopKind};
use crate::turn::compact::next::tests::Log;

const NOVA: &str = "bedrock/amazon.nova-pro-v1:0";

fn log(turns: &[(&str, u64)]) -> Log {
    let mut log = Log::default();
    for (model, input) in turns {
        log.turn(model, *input, StopKind::EndTurn);
    }
    log
}

#[test]
fn e81_e82_e83_the_previous_calls_on_the_model_are_counted_up_to_two() {
    let previous = |turns: &[(&str, u64)]| log(turns).previous(NOVA);
    assert_eq!(previous(&[]), None);
    assert_eq!(previous(&[(NOVA, 9_000)]), Some(PreviousCall { prompt_tokens: 9_000, turns: 1 }));
    let three = [(NOVA, 1), (NOVA, 6_000), (NOVA, 12_000)];
    assert_eq!(previous(&three), Some(PreviousCall { prompt_tokens: 12_000, turns: 2 }));
}

#[test]
fn e85_a_call_to_another_model_is_no_previous_call() {
    assert_eq!(log(&[(NOVA, 5_000), ("claude-opus-5-5", 5_000)]).previous(NOVA), None);
    let after_a_switch = log(&[("claude-opus-5-5", 5_000), (NOVA, 6_000)]).previous(NOVA);
    assert_eq!(after_a_switch, Some(PreviousCall { prompt_tokens: 6_000, turns: 1 }));
}

#[test]
fn e86_a_compaction_leaves_no_turn_whose_last_message_is_in_the_request() {
    let mut log = log(&[(NOVA, 5_000), (NOVA, 5_000), (NOVA, 5_000)]);
    log.compaction(NOVA, true, false);
    assert_eq!(log.previous(NOVA), Some(PreviousCall { prompt_tokens: 15_000, turns: 0 }));
    log.compaction(NOVA, false, true);
    assert_eq!(log.previous(NOVA), None, "a failed call counted nothing");
}
