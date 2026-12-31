//! What the session's step takes with an interrupt, the calls it closes, and
//! which threads it holds.

use agents::types::{Multiagent, RosterMember};
use sessions::events::{AgentEvent, ConfirmationResult, SessionEvent, StopReason};
use shared::ContentBlock;

use super::super::status::{arrived_for, held};
use super::super::take::{Taken, lapse, stop, take};
use super::super::team::Thread;
use super::*;

const INTERRUPTED: &str = "Tool execution was interrupted before completion. Please retry.";

fn done(payload: impl Into<EventPayload>) -> Event {
    Event { processed_at: Some(Timestamp::now()), ..Event::new(payload.into()) }
}

fn queued(payload: UserEvent) -> Event {
    Event::new(payload.into())
}

fn on(thread: &ThreadId, e: Event) -> Event {
    Event { session_thread_id: Some(thread.clone()), ..e }
}

fn message(text: &str) -> UserEvent {
    UserEvent::Message { content: vec![ContentBlock::text(text)] }
}

fn start() -> Event {
    done(SpanEvent::ModelRequestStart {})
}

fn builtin(permission: &str) -> Event {
    done(AgentEvent::ToolUse {
        name: "bash".into(),
        input: json!({}),
        evaluated_permission: Some(permission.into()),
        evaluation: None,
    })
}

fn custom() -> Event {
    done(AgentEvent::CustomToolUse { name: "lookup".into(), input: json!({}) })
}

fn mcp(permission: &str) -> Event {
    let call = json!({"type": "agent.mcp_tool_use", "mcp_server_name": "docs", "name": "find",
        "input": {}, "evaluated_permission": permission});
    done(serde_json::from_value::<EventPayload>(call).unwrap())
}

fn confirm(call: &Event, result: ConfirmationResult) -> Event {
    queued(UserEvent::ToolConfirmation { tool_use_id: call.id.clone(), result, deny_message: None })
}

fn idle(stop_reason: StopReason) -> Event {
    done(SessionEvent::ThreadStatusIdle { agent_name: "a".into(), stop_reason, stop_details: None })
}

fn running() -> Event {
    done(SessionEvent::ThreadStatusRunning { agent_name: "a".into() })
}

/// The session's own step over `log`, on a cloud environment.
fn taken(session: &Session, log: &[Event]) -> Taken {
    take(log, session, true, &Default::default(), &Default::default(), None)
}

/// The results the interrupt in `log` posts.
fn closed(session: &Session, log: &[Event]) -> Vec<Event> {
    let step = taken(session, log);
    step.all.iter().flat_map(|(t, h)| stop(t, h, &step.read)).collect()
}

/// The results a later step posts for the calls the interrupt in `log` left open.
fn left(session: &Session, log: &[Event]) -> Vec<Event> {
    let step = taken(session, log);
    step.all.iter().flat_map(|(t, h)| lapse(t, h, &step.read)).collect()
}

#[test]
fn an_interrupt_answers_every_open_call_as_its_kind_records_one() {
    let session = session();
    let calls = [builtin("allow"), builtin("ask"), custom(), mcp("allow"), mcp("ask")];
    let mut log = vec![done(message("go")), start()];
    log.extend(calls.iter().cloned());
    log.push(queued(UserEvent::Interrupt {}));
    let results = wire(&closed(&session, &log));
    let want = [
        ("agent.tool_result", "tool_use_id"),
        ("agent.tool_result", "tool_use_id"),
        ("user.custom_tool_result", "custom_tool_use_id"),
        ("agent.mcp_tool_result", "mcp_tool_use_id"),
        ("agent.mcp_tool_result", "mcp_tool_use_id"),
    ];
    assert_eq!(results.len(), calls.len(), "{results:?}");
    for ((got, (kind, field)), call) in results.iter().zip(want).zip(&calls) {
        assert_eq!((&got["type"], &got[field]), (&json!(kind), &json!(call.id)));
        assert_eq!((&got["is_error"], &got["content"][0]["text"]), (&json!(true), &json!(INTERRUPTED)));
        assert!(got["processed_at"].is_string(), "the client has nothing left to send");
    }
}

#[test]
fn a_delegate_s_open_call_is_answered_on_its_own_thread() {
    let (session, Thread { id: thread, .. }) = team();
    let log = vec![
        on(&thread, done(SessionEvent::ThreadCreated { agent_name: "helper".into() })),
        on(&thread, start()),
        on(&thread, custom()),
        queued(UserEvent::Interrupt {}),
    ];
    let results = closed(&session, &log);
    assert_eq!(results.len(), 2, "the result, then the idle");
    assert!(results.iter().all(|e| e.session_thread_id.as_ref() == Some(&thread)));
}

#[test]
fn an_interrupt_s_step_leaves_what_the_client_sent_after_it() {
    let session = session();
    let (before, stop, after) =
        (queued(message("one")), queued(UserEvent::Interrupt {}), queued(message("two")));
    let step = taken(&session, &[before.clone(), stop.clone(), after.clone()]);
    assert_eq!(step.taken, [before.id, stop.id.clone()], "the message after it starts the next turn");
    let last = queued(UserEvent::Interrupt {});
    let step = taken(&session, &[stop.clone(), last.clone()]);
    assert_eq!(step.taken, [stop.id, last.id], "two in a row are taken together");
    let step = taken(&session, std::slice::from_ref(&after));
    assert_eq!(step.taken, [after.id]);
}

#[test]
fn an_answer_to_a_call_that_has_its_result_leads_to_nothing() {
    let session = session();
    let call = builtin("ask");
    let result = done(AgentEvent::ToolResult {
        tool_use_id: call.id.clone(),
        content: vec![ContentBlock::text(INTERRUPTED)],
        is_error: true,
    });
    let open = [done(message("go")), start(), call.clone()];
    let shut = [&open[..], &[done(UserEvent::Interrupt {}), result]].concat();
    let sent = UserEvent::ToolResult { tool_use_id: call.id.clone(), content: Vec::new(), is_error: false };
    let late =
        [confirm(&call, ConfirmationResult::Deny), confirm(&call, ConfirmationResult::Allow), queued(sent)];
    for answer in late {
        let step = taken(&session, &[&shut[..], std::slice::from_ref(&answer)].concat());
        assert_eq!(step.taken, [answer.id], "it is taken");
        assert!(step.answers.is_empty() && !step.allowed && step.due.is_empty());
    }
    let deny = confirm(&call, ConfirmationResult::Deny);
    let step = taken(&session, &[&open[..], std::slice::from_ref(&deny)].concat());
    assert_eq!(step.answers.len(), 1, "a deny in time answers the call");
    let step = taken(&session, &[done(message("go")), deny]);
    assert!(step.answers.is_empty(), "a compaction covered the call and its result");
}

#[test]
fn of_two_answers_to_a_call_only_the_first_leads_to_a_result() {
    let session = session();
    let call = builtin("ask");
    let open = [done(message("go")), start(), call.clone()];
    let deny = || confirm(&call, ConfirmationResult::Deny);
    let sent = || {
        let content = Vec::new();
        queued(UserEvent::ToolResult { tool_use_id: call.id.clone(), content, is_error: false })
    };
    for both in [[deny(), deny()], [sent(), deny()], [deny(), sent()], [sent(), sent()]] {
        let step = taken(&session, &[&open[..], &both].concat());
        assert_eq!(step.answers.len(), 1, "{both:?}");
    }
    // On `self_hosted` the worker's result is the call's only one.
    let result = Event { processed_at: Some(Timestamp::now()), ..sent() };
    let log = [&open[..], &[result, deny()]].concat();
    let step = take(&log, &session, false, &Default::default(), &Default::default(), None);
    assert!(step.answers.is_empty());
}

#[test]
fn a_message_that_arrives_while_the_interrupt_is_taken_is_not_held() {
    // The interrupt's step writes its idle after the message is in the log.
    let session = session();
    let primary = Thread::primary(&session);
    let log = [
        on(&primary.id, running()),
        done(UserEvent::Interrupt {}),
        done(message("instead, do this")),
        on(&primary.id, idle(StopReason::EndTurn {})),
    ];
    assert!(!held(&log, &primary));
    let before = [log[0].clone(), log[2].clone(), log[1].clone(), log[3].clone()];
    assert!(held(&before, &primary), "one sent before the interrupt is stopped with its turn");
}

#[test]
fn an_answer_to_a_delegate_s_closed_call_does_not_resume_it() {
    let session = session();
    let mut helper = Thread::primary(&session);
    (helper.id, helper.primary) = (ThreadId::generate(), false);
    let call = on(&helper.id, custom());
    let answer = |is_error| {
        let content = Vec::new();
        done(UserEvent::CustomToolResult { custom_tool_use_id: call.id.clone(), content, is_error })
    };
    let log = [
        on(&helper.id, running()),
        call.clone(),
        done(UserEvent::Interrupt {}),
        on(&helper.id, answer(true)),
        on(&helper.id, idle(StopReason::EndTurn {})),
        on(&helper.id, answer(false)),
    ];
    assert!(held(&log, &helper), "the interrupt closed the call");
}

/// A session with a `helper` agent, and the thread it opened for it.
fn team() -> (Session, Thread) {
    let mut session = session();
    let mut agent = session.agent.clone();
    agent.config.name = "helper".into();
    session.agent.config.multiagent =
        Some(Multiagent::Coordinator { agents: vec![RosterMember::Snapshot(Box::new(agent))] });
    let mut helper = Thread::primary(&session);
    (helper.id, helper.primary) = (ThreadId::generate(), false);
    (session, helper)
}

#[test]
fn a_delegate_whose_call_is_closed_after_its_idle_stays_held() {
    // Its reply landed after the interrupt had idled it.
    let (session, helper) = team();
    let mut log = vec![
        on(&helper.id, done(SessionEvent::ThreadCreated { agent_name: "helper".into() })),
        on(&helper.id, running()),
        on(&helper.id, start()),
        done(UserEvent::Interrupt {}),
        on(&helper.id, idle(StopReason::EndTurn {})),
        on(&helper.id, custom()),
    ];
    let step = taken(&session, &log);
    let (thread, history) = step.all.iter().find(|(t, _)| t.id == helper.id).unwrap();
    let closed = lapse(thread, history, &step.read);
    assert_eq!(closed.len(), 2, "the result, then the idle");
    log.extend(closed.into_iter().map(|e| Event { processed_at: Some(Timestamp::now()), ..e }));
    assert!(held(&log, &helper), "the loop's own result is no input");
    assert!(left(&session, &log).is_empty(), "with nothing to close it stays as it was");
}

#[test]
fn a_late_answer_does_not_keep_a_delegate_s_turn_open() {
    let (_, helper) = team();
    let call = on(&helper.id, custom());
    let answer = || UserEvent::CustomToolResult {
        custom_tool_use_id: call.id.clone(),
        content: Vec::new(),
        is_error: false,
    };
    let open = [call.clone()];
    assert!(arrived_for(&helper, &open, &[queued(answer())]), "the answer to an open call");
    let closed = [call.clone(), on(&helper.id, done(answer()))];
    assert!(!arrived_for(&helper, &closed, &[queued(answer())]), "the call has its result");
}

#[test]
fn a_call_an_earlier_interrupt_left_open_gets_its_result_on_every_thread() {
    let (session, helper) = team();
    let stopped = [
        done(message("go")),
        start(),
        mcp("ask"),
        on(&helper.id, done(SessionEvent::ThreadCreated { agent_name: "helper".into() })),
        on(&helper.id, start()),
        on(&helper.id, custom()),
        done(UserEvent::Interrupt {}),
    ];
    let log = [&stopped[..], &[queued(message("hello?"))]].concat();
    let results = left(&session, &log);
    let kinds: Vec<Value> = wire(&results).iter().map(|e| e["type"].clone()).collect();
    let want = ["agent.mcp_tool_result", "user.custom_tool_result", "session.thread_status_idle"];
    assert_eq!(kinds, want.map(|k| json!(k)));
    assert_eq!(results[1].session_thread_id, Some(helper.id.clone()));
    assert!(left(&session, &[&stopped[..], &results[..]].concat()).is_empty(), "each call gets one result");
    assert!(left(&session, &stopped[..6]).is_empty(), "with no interrupt the calls wait");
}

#[test]
fn a_call_that_lands_after_the_interrupt_is_closed_by_the_session_s_step_alone() {
    let session = session();
    let primary = Thread::primary(&session).id;
    let goes_on = |log: &[Event]| {
        take(log, &session, true, &Default::default(), &Default::default(), Some(&primary)).goes_on()
    };
    let stopped = [done(message("go")), start(), done(UserEvent::Interrupt {})];
    let call = mcp("allow");
    // The message is taken before the call lands, still queued, or not sent.
    let taken_first = [&stopped[..], &[done(message("hello?")), call.clone()]].concat();
    let queued_after = [&stopped[..], &[call.clone(), queued(message("hello?"))]].concat();
    let alone = [&stopped[..], std::slice::from_ref(&call)].concat();
    for (log, resumes) in [(taken_first, true), (queued_after, false), (alone, false)] {
        assert!(!goes_on(&log), "the thread's step runs nothing and leaves the call");
        let results = left(&session, &log);
        let of_call = wire(&results).iter().filter(|e| e["type"] == "agent.mcp_tool_result").count();
        assert_eq!(of_call, 1);
        let answered = [&log[..], &results[..]].concat();
        assert!(left(&session, &answered).is_empty(), "the call gets one result");
        assert_eq!(goes_on(&answered), resumes, "it goes on once the client's message is taken");
    }
}
