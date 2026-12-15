//! An input a call did not read replays after that call, as the prompt sends it.

use super::*;
use crate::turn::compact::checkpoint::{Checkpoint, view};
use crate::turn::sent::{as_sent, beside, took};

fn report(from: &str) -> Event {
    ev(AgentEvent::ThreadMessageReceived {
        content: vec![ContentBlock::text(from)],
        from_agent_name: from.into(),
        from_session_thread_id: ThreadId::generate(),
    })
}

fn sent(events: &[Event], kept: &Kept) -> History {
    let refs: Vec<&Event> = events.iter().collect();
    rebuild(&view(&refs, kept).prompt, &HashMap::new(), kept)
}

fn texts(m: &Message) -> Vec<&str> {
    m.content
        .iter()
        .filter_map(|b| match b {
            Block::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn ids(events: &[&Event]) -> Vec<EventId> {
    events.iter().map(|e| e.id.clone()).collect()
}

/// Stage session sesn_01y7Zp2zEhLPeMEdcEnEOJLO: the bid-extractor's report was
/// committed after the orchestrator's step read the log and before its start.
#[test]
fn a_report_committed_while_a_call_was_read_replays_after_its_reply() {
    let (go, s1, s2) = (user("go"), start(), start());
    let call = tool_use("bash", "allow");
    let (done, late) = (result(&call, "ok"), report("bid-extractor"));
    let thought = ev(AgentEvent::Thinking { content: None });
    let blocks = json!({"thinking": [{"type": "thinking", "thinking": "", "signature": "sig"}]});
    let kept: Kept = HashMap::from([
        (s1.id.clone(), beside(std::slice::from_ref(&go.id))),
        (s2.id.clone(), beside(&[])),
        (thought.id.clone(), blocks),
    ]);
    let log = [go, s1.clone(), call, end(&s1), done, late, s2.clone(), thought, end(&s2)];
    let h = sent(&log, &kept);
    let roles: Vec<Role> = h.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
    assert!(matches!(h.messages[2].content[..], [Block::ToolResult { .. }]), "s2 read the result alone");
    assert!(matches!(h.messages[3].content[0], Block::Thinking { .. }));
    assert_eq!(texts(&h.messages[4]), ["bid-extractor"], "the report follows s2's reply");
    assert!(h.awaits_model(), "the report is answered next");
}

#[test]
fn a_message_still_queued_when_a_call_read_the_log_replays_after_it() {
    let (go, s1, s2) = (user("go"), start(), start());
    let mut queued = user("also this");
    queued.processed_at = None;
    let at_read = [go.clone(), s1.clone(), end(&s1), queued.clone()];
    let seen = took(&view(&at_read.iter().collect::<Vec<_>>(), &HashMap::new()).prompt);
    assert!(seen.is_empty(), "a queued message is not read yet");
    queued.processed_at = Some(Timestamp::now());
    let kept: Kept = HashMap::from([(s2.id.clone(), beside(&seen))]);
    let h = sent(&[go, s1.clone(), end(&s1), queued, s2.clone(), end(&s2)], &kept);
    assert_eq!(texts(h.messages.last().unwrap()), ["also this"]);
}

#[test]
fn an_input_the_call_took_stays_before_it() {
    let (go, s) = (user("go"), start());
    let kept: Kept = HashMap::from([(s.id.clone(), beside(std::slice::from_ref(&go.id)))]);
    let h = sent(&[go, s.clone(), end(&s)], &kept);
    assert_eq!(texts(&h.messages[0]), ["go"]);
}

#[test]
fn a_call_with_nothing_kept_replays_in_log_order() {
    let s = start();
    let h = build(&[user("go"), report("a"), s.clone(), end(&s)]);
    assert_eq!(texts(&h.messages[0]).len(), 2);
}

#[test]
fn late_inputs_keep_their_order_and_wait_for_the_next_call() {
    let (go, s1, s2) = (user("go"), start(), start());
    let (a, stop, b) = (report("a"), ev(UserEvent::Interrupt {}), report("b"));
    let e1 = end(&s1);
    let kept: Kept =
        HashMap::from([(s1.id.clone(), beside(std::slice::from_ref(&go.id))), (s2.id.clone(), beside(&[]))]);
    let log = [go.clone(), a.clone(), stop.clone(), b.clone(), s1.clone(), e1.clone(), s2.clone()];
    let moved = as_sent(&log.iter().collect::<Vec<_>>(), &kept);
    let want = [&go, &s1, &e1, &a, &stop, &b, &s2];
    assert_eq!(ids(&moved), want.iter().map(|e| e.id.clone()).collect::<Vec<_>>());
}

#[test]
fn an_input_moved_past_a_checkpoint_s_cut_stays_in_the_prompt() {
    let (go, s1, s2) = (user("go"), start(), start());
    let (late, e1) = (report("late"), end(&s1));
    let compacted = ev(AgentEvent::ThreadContextCompacted {});
    let cp =
        Checkpoint { through: e1.id.clone(), through_seq: 0, model: "m".into(), block: None, summary: None };
    let kept: Kept = HashMap::from([
        (s1.id.clone(), beside(std::slice::from_ref(&go.id))),
        (compacted.id.clone(), cp.kept()),
    ]);
    let log = [go, late.clone(), s1, e1, compacted, s2];
    let refs: Vec<&Event> = log.iter().collect();
    let prompt = view(&refs, &kept).prompt;
    assert_eq!(prompt.first().map(|e| &e.id), Some(&late.id), "the summary never covered it");
}
