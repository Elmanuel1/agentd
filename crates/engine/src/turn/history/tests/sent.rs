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
        (s1.id.clone(), beside(std::slice::from_ref(&go.id), "m")),
        (s2.id.clone(), beside(&[], "m")),
        (thought.id.clone(), blocks),
    ]);
    let log = [go, s1.clone(), call, end(&s1), done, late, s2.clone(), thought, end(&s2)];
    let h = sent(&log, &kept);
    let roles: Vec<Role> = h.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [Role::User, Role::Assistant, Role::User, Role::Assistant, Role::User]);
    assert!(matches!(h.messages[2].content[..], [Block::ToolResult { .. }]), "s2 read the result alone");
    assert!(matches!(h.messages[3].content[0], Block::Thinking { .. }));
    let after = texts(&h.messages[4]);
    assert!(
        after.len() == 1 && after[0].contains("bid-extractor"),
        "the report follows s2's reply: {after:?}"
    );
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
    let kept: Kept = HashMap::from([(s2.id.clone(), beside(&seen, "m"))]);
    let h = sent(&[go, s1.clone(), end(&s1), queued, s2.clone(), end(&s2)], &kept);
    assert_eq!(texts(h.messages.last().unwrap()), ["also this"]);
}

#[test]
fn an_input_the_call_took_stays_before_it() {
    let (go, s) = (user("go"), start());
    let kept: Kept = HashMap::from([(s.id.clone(), beside(std::slice::from_ref(&go.id), "m"))]);
    let h = sent(&[go, s.clone(), end(&s)], &kept);
    assert_eq!(texts(&h.messages[0]), ["go"]);
}

#[test]
fn a_call_with_nothing_kept_replays_in_log_order() {
    let (s1, s2) = (start(), start());
    let (go, late) = (user("go"), report("late"));
    let kept: Kept = HashMap::new();
    let log = [go.clone(), s1.clone(), end(&s1), late.clone(), s2.clone()];
    let refs: Vec<&Event> = log.iter().collect();
    assert_eq!(ids(&as_sent(&refs, &kept)), ids(&refs));
}

#[test]
fn late_inputs_keep_their_order_and_land_before_the_call_that_took_them() {
    let (go, s1, s2) = (user("go"), start(), start());
    let (a, stop, b) = (report("a"), ev(UserEvent::Interrupt {}), report("b"));
    let e1 = end(&s1);
    let after = [a.id.clone(), stop.id.clone(), b.id.clone()];
    let kept: Kept = HashMap::from([
        (s1.id.clone(), beside(std::slice::from_ref(&go.id), "m")),
        (s2.id.clone(), beside(&after, "m")),
    ]);
    let log = [go.clone(), a.clone(), stop.clone(), b.clone(), s1.clone(), e1.clone(), s2.clone()];
    let moved = as_sent(&log.iter().collect::<Vec<_>>(), &kept);
    assert_eq!(ids(&moved), ids(&[&go, &s1, &e1, &a, &stop, &b, &s2]));
}

#[test]
fn inputs_no_call_took_yet_stay_at_the_end_in_their_order() {
    let (go, s1, s2) = (user("go"), start(), start());
    let (a, b) = (report("a"), report("b"));
    let kept: Kept = HashMap::from([
        (s1.id.clone(), beside(std::slice::from_ref(&go.id), "m")),
        (s2.id.clone(), beside(&[], "m")),
    ]);
    let log = [go.clone(), a.clone(), b.clone(), s1.clone(), s2.clone()];
    let moved = as_sent(&log.iter().collect::<Vec<_>>(), &kept);
    assert_eq!(ids(&moved), ids(&[&go, &s1, &s2, &a, &b]));
}

#[test]
fn a_message_the_summary_covers_does_not_come_back_as_a_new_one() {
    let (first, second, s2, m2) = (
        user("first"),
        user("second"),
        start(),
        ev(AgentEvent::Message { content: vec![ContentBlock::text("two")] }),
    );
    let (e2, third, s3, e3) = (end(&s2), user("third"), start(), end(&s2));
    let compacted = ev(AgentEvent::ThreadContextCompacted {});
    let cp = Checkpoint {
        through: second.id.clone(),
        through_seq: 5,
        from_seq: Some(5),
        continued: 0,
        model: "m".into(),
        block: None,
        summary: None,
    };
    let numbered = |mut kept: serde_json::Value, seq: i64| {
        kept["seq"] = seq.into();
        kept
    };
    let took = |e: &Event| beside(std::slice::from_ref(&e.id), "m");
    let kept: Kept = HashMap::from([
        (first.id.clone(), numbered(serde_json::json!({}), 1)),
        (second.id.clone(), numbered(serde_json::json!({}), 5)),
        (s2.id.clone(), numbered(took(&second), 6)),
        (third.id.clone(), numbered(serde_json::json!({}), 9)),
        (s3.id.clone(), numbered(took(&third), 10)),
        (compacted.id.clone(), cp.kept()),
    ]);
    // A read from the checkpoint still brings every message of the client.
    let log =
        [first, second, s2.clone(), m2.clone(), e2.clone(), third.clone(), s3.clone(), e3.clone(), compacted];
    let prompt = view(&log.iter().collect::<Vec<_>>(), &kept).prompt;
    assert_eq!(ids(&prompt), ids(&[&s2, &m2, &e2, &third, &s3, &e3]));
}

#[test]
fn an_input_moved_past_a_checkpoint_s_cut_stays_in_the_prompt() {
    let (go, s1, s2) = (user("go"), start(), start());
    let (e1, late, read, e2) = (end(&s1), report("late"), user("read"), end(&s2));
    let compacted = ev(AgentEvent::ThreadContextCompacted {});
    let cp = Checkpoint {
        through: read.id.clone(),
        through_seq: 0,
        from_seq: None,
        continued: 0,
        model: "m".into(),
        block: None,
        summary: None,
    };
    let kept: Kept = HashMap::from([
        (s1.id.clone(), beside(std::slice::from_ref(&go.id), "m")),
        (s2.id.clone(), beside(std::slice::from_ref(&read.id), "m")),
        (compacted.id.clone(), cp.kept()),
    ]);
    // The late report is numbered before `read`, which the summary covers, so
    // the next step reads from the report on (`from_seq` is its seq).
    let log = [late.clone(), read, s2, e2.clone(), compacted];
    let refs: Vec<&Event> = log.iter().collect();
    let prompt = view(&refs, &kept).prompt;
    assert_eq!(ids(&prompt).last(), Some(&late.id), "the summary never covered it");
    let whole = [go, s1, e1].iter().chain(&log).cloned().collect::<Vec<_>>();
    let refs: Vec<&Event> = whole.iter().collect();
    assert_eq!(ids(&view(&refs, &kept).prompt), ids(&prompt), "the same prompt as from the whole log");
}

/// A model call that started without having read the interrupt before it.
fn stopped_late() -> (Vec<Event>, Kept) {
    let (go, s1, stop, s2) = (user("go"), start(), ev(UserEvent::Interrupt {}), start());
    let kept: Kept = HashMap::from([
        (s1.id.clone(), beside(std::slice::from_ref(&go.id), "m")),
        (s2.id.clone(), beside(&[], "m")),
    ]);
    let call = tool_use("bash", "allow");
    let ran = result(&call, "ok");
    let log = vec![go, s1.clone(), stop, end(&s1), s2.clone(), call, end(&s2), ran];
    (log, kept)
}

#[test]
fn a_message_sent_after_an_interrupt_a_call_did_not_read_is_answered() {
    let (mut log, kept) = stopped_late();
    let h = sent(&log, &kept);
    assert!(h.halted && !h.awaits_model(), "the interrupt still stops the turn");
    log.push(user("hello?"));
    let h = sent(&log, &kept);
    assert!(!h.halted && h.awaits_model(), "the message came after the interrupt");
    log.extend([ev(UserEvent::Interrupt {}), user("anyone?")]);
    let h = sent(&log, &kept);
    assert!(h.awaits_model(), "so did the one after a second interrupt");
    assert_eq!(texts(h.messages.last().unwrap()), ["hello?", "anyone?"]);
}

#[test]
fn an_input_moved_ahead_of_a_later_one_replays_where_its_call_read_it() {
    let (mut log, mut kept) = stopped_late();
    log.push(user("hello?"));
    let refs: Vec<&Event> = log.iter().collect();
    let read = as_sent(&refs, &kept);
    let s3 = start();
    kept.insert(s3.id.clone(), beside(&took(&read), "m"));
    let mut want = ids(&read);
    want.push(s3.id.clone());
    log.push(s3);
    assert_eq!(ids(&as_sent(&log.iter().collect::<Vec<_>>(), &kept)), want);
}

#[test]
fn a_call_that_read_a_moved_input_last_replays_it_last() {
    // `took` lists the inputs in the order its call sent them.
    let (go, a, b) = (user("go"), report("a"), report("b"));
    let (s1, s2) = (start(), start());
    let kept: Kept = HashMap::from([
        (s1.id.clone(), beside(std::slice::from_ref(&go.id), "m")),
        (s2.id.clone(), beside(&[b.id.clone(), a.id.clone()], "m")),
    ]);
    let log = [go.clone(), a.clone(), s1.clone(), b.clone(), s2.clone()];
    assert_eq!(ids(&as_sent(&log.iter().collect::<Vec<_>>(), &kept)), ids(&[&go, &s1, &b, &a, &s2]));
}
