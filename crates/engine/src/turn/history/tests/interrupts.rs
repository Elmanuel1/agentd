//! A thread an interrupt stopped.

use super::*;

#[test]
fn an_interrupt_halts_the_thread_until_the_client_sends_more() {
    let s1 = start();
    let mut interrupt = ev(UserEvent::Interrupt {});
    interrupt.processed_at = Some(shared::Timestamp::now());
    let h = build(&[user("go"), s1.clone(), interrupt.clone()]);
    assert!(h.halted && !h.awaits_model(), "an interrupted turn does not call the model again");
    let h = build(&[user("go"), s1, interrupt, user("again")]);
    assert!(!h.halted && h.awaits_model());
}

fn stop() -> Event {
    ev(UserEvent::Interrupt {})
}

#[test]
fn a_call_an_interrupt_left_open_is_over_once_the_client_sends_more() {
    let (s1, call) = (start(), tool_use("bash", "ask"));
    let stopped = [user("go"), s1, call.clone(), stop()];
    let h = build(&stopped);
    assert_eq!(h.unanswered.len(), 1, "the interrupt alone answers nothing here");
    let log = [&stopped[..], &[user("again")]].concat();
    let h = build(&log);
    assert!(h.unanswered.is_empty() && h.awaits_model(), "the message is answered next");
    assert_eq!(h.lapsed.len(), 1, "the call still has no result in the log");
    let last = &h.messages.last().unwrap().content;
    assert!(
        matches!(&last[..], [Block::ToolResult { tool_use_id, is_error: true, .. }, Block::Text { text }]
            if tool_use_id == call.id.as_str() && text == "again"),
        "{last:?}"
    );
    // The call's own result, when there is one, is what the model reads.
    let h = build(&[&log[..], &[result(&call, "ran")]].concat());
    assert!(h.lapsed.is_empty());
    let last = &h.messages.last().unwrap().content;
    assert!(matches!(&last[0], Block::ToolResult { content, .. } if content == "ran"), "{last:?}");
}

#[test]
fn a_call_still_waits_after_a_message_when_no_interrupt_came() {
    let h = build(&[user("go"), start(), tool_use("bash", "ask"), user("and this")]);
    assert_eq!(h.unanswered.len(), 1);
    assert!(!h.awaits_model());
}

#[test]
fn a_call_made_after_the_client_resumed_waits_as_any_other() {
    let log = [user("go"), start(), stop(), user("again"), start(), tool_use("bash", "ask")];
    let h = build(&log);
    assert_eq!(h.unanswered.len(), 1, "it came after the interrupt was over");
}
