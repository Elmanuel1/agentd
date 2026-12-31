//! What the session's step takes with an interrupt, the calls it closes, and
//! which threads it holds.

use agents::types::{Multiagent, RosterMember};
use sessions::events::{AgentEvent, ConfirmationResult, SessionEvent, StopReason};
use shared::ContentBlock;

use super::super::status::held;
use super::super::take::{Taken, cut_off, take};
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
    taken(session, log).all.iter().flat_map(|(t, h)| cut_off(&t.turn(), h, log)).collect()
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
    let mut session = session();
    let mut helper = session.agent.clone();
    helper.config.name = "helper".into();
    session.agent.config.multiagent =
        Some(Multiagent::Coordinator { agents: vec![RosterMember::Snapshot(Box::new(helper))] });
    let thread = ThreadId::generate();
    let log = vec![
        on(&thread, done(SessionEvent::ThreadCreated { agent_name: "helper".into() })),
        on(&thread, start()),
        on(&thread, custom()),
        queued(UserEvent::Interrupt {}),
    ];
    let results = closed(&session, &log);
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].session_thread_id, Some(thread));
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
    let open = vec![done(message("go")), start(), call.clone()];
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
    let step = taken(&session, &[&open[..], &[deny]].concat());
    assert_eq!(step.answers.len(), 1, "a deny in time answers the call");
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
