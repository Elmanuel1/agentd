//! An input committed while a call ran replays after that call.

use super::*;

fn report(from: &str) -> Event {
    ev(AgentEvent::ThreadMessageReceived {
        content: vec![ContentBlock::text("done")],
        from_agent_name: from.into(),
        from_session_thread_id: ThreadId::generate(),
    })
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

#[test]
fn a_report_committed_after_a_call_read_the_log_replays_after_that_call() {
    let (s1, s2) = (start(), start());
    let (go, late) = (user("go"), report("bid-extractor"));
    let thought = ev(AgentEvent::Thinking { content: None });
    let blocks = json!({"thinking": [{"type": "thinking", "thinking": "", "signature": "sig"}]});
    let kept: Kept =
        HashMap::from([(s2.id.clone(), json!({READ_THROUGH: go.id})), (thought.id.clone(), blocks)]);
    let log = [go, s1.clone(), end(&s1), late, s2.clone(), thought, end(&s2)];
    let h = rebuild(&log.iter().collect::<Vec<_>>(), &HashMap::new(), &kept);
    let roles: Vec<Role> = h.messages.iter().map(|m| m.role).collect();
    assert_eq!(roles, [Role::User, Role::Assistant, Role::User]);
    assert_eq!(texts(&h.messages[0]), ["go"], "the call never saw the report");
    assert!(matches!(h.messages[1].content[0], Block::Thinking { .. }));
    assert_eq!(texts(&h.messages[2]).len(), 1, "the report follows the call's reply");
}

#[test]
fn a_call_with_no_read_point_kept_replays_in_log_order() {
    let s = start();
    let (go, late) = (user("go"), report("bid-extractor"));
    let log = [go, late, s.clone(), end(&s)];
    let h = build(&log);
    assert_eq!(texts(&h.messages[0]).len(), 2);
}

#[test]
fn only_inputs_move_and_each_keeps_its_order() {
    let s = start();
    let go = user("go");
    let (a, b) = (report("a"), report("b"));
    let kept: Kept = HashMap::from([(s.id.clone(), json!({READ_THROUGH: go.id}))]);
    let log = [go.clone(), a.clone(), b.clone(), s.clone(), end(&s)];
    let moved = sent::as_sent(&log.iter().collect::<Vec<_>>(), &kept);
    let ids: Vec<&EventId> = moved.iter().map(|e| &e.id).collect();
    assert_eq!(ids, [&go.id, &s.id, &a.id, &b.id, &log[4].id]);
}
